import React, { useEffect, useMemo, useRef, useState } from "react";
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
  Plus,
  RefreshCw,
  Sparkles,
  Trash2,
} from "lucide-react";
import {
  Badge,
  CodeBlock,
  CopyButton,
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
  type Misconception,
  type ProjectRef,
  type TermEntry,
  type TermHit,
} from "@tcer/ui";
import {
  desktopApi,
  triggerBrowserDownload,
  type DeleteOutcomeDto,
  type DeletePreviewDto,
  type HiddenEntry,
  type SessionIdentity,
  type StoredUploadConfig,
  type TermbaseBundleDto,
  type UpdateCheckDto,
  type UploadPreviewDto,
  type WeeklyBundleDto,
  type WeeklyProjectSummaryDto,
} from "../ipc";
import { OutboundConfirmModal } from "./InsightsAndSemantics";

function fmtTok(n: number): string {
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

/* ==========================================================================
   1. Termbase Workbench (术语库工作台)
   ========================================================================== */

const EMPTY_TERM: TermEntry = {
  slug: "",
  pref_label: "",
  term_en: "",
  alt_labels: [],
  status: "active",
  mda_layer: "mechanics",
  definition: "",
  renderings: {},
  misconceptions: [],
  notes: "",
  owner: "",
};

// Canonical roles accepted by tcer_core::termbase validation
const PRIMARY_RENDERING_ROLES: { key: string; label: string; placeholder: string }[] = [
  {
    key: "eng",
    label: "工程研发视角",
    placeholder: "面向工程师的实现口径、数据结构或代码边界…",
  },
  {
    key: "designer",
    label: "产品与策划视角",
    placeholder: "面向产品经理与业务策划的机制语义与预期行为…",
  },
  {
    key: "ux",
    label: "交互与设计视角",
    placeholder: "面向设计师的界面呈现、状态反馈与感知规则…",
  },
  {
    key: "qa",
    label: "质量与管理验收视角",
    placeholder: "面向测试验收与项目管理的度量口径与判定标准…",
  },
];

const EXTENDED_RENDERING_ROLES: { key: string; label: string }[] = [
  { key: "art", label: "视觉美术视角" },
  { key: "audio", label: "音频表现视角" },
];

function roleDisplayName(role: string): string {
  switch ((role || "").trim().toLowerCase()) {
    case "eng":
    case "engineering":
    case "developer":
    case "program":
      return "工程研发";
    case "pm":
    case "product":
      return "产品管理";
    case "designer":
    case "design":
      return "产品策划";
    case "ux":
      return "交互设计";
    case "qa":
    case "test":
      return "质量与管理";
    case "mgmt":
    case "management":
      return "工程管理";
    case "art":
      return "视觉美术";
    case "audio":
    case "sound":
      return "音频设计";
    case "":
      return "通用跨职能";
    default:
      return "跨职能角色";
  }
}

function mdaLayerLabel(layer: string): string {
  switch (layer) {
    case "mechanics":
      return "机制层";
    case "dynamics":
      return "动态层";
    case "aesthetics":
      return "体验层";
    case "cross":
      return "跨层";
    case "":
      return "通用层";
    default:
      return "通用层";
  }
}

function termStatusLabel(status: string): string {
  switch (status) {
    case "active":
      return "生效";
    case "draft":
      return "草稿";
    case "deprecated":
      return "已废弃";
    default:
      return "生效";
  }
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

/**
 * Deduplicate overlapping TermHit intervals on Unicode scalar offsets `[start, end)`.
 * Longest span wins so `"自返工率"` (`[s, s+4)`) suppresses overlapping `"返工率"` (`[s+1, s+4)`).
 */
function dedupeOverlappingTermHits(hits: TermHit[]): TermHit[] {
  const valid = hits.filter(
    (h) =>
      typeof h.start === "number" &&
      typeof h.end === "number" &&
      h.end > h.start,
  );
  const prioritized = [...valid].sort((a, b) => {
    const lenDiff = b.end - b.start - (a.end - a.start);
    if (lenDiff !== 0) return lenDiff;
    const aCanonical = a.matched_label === a.term.pref_label ? 1 : 0;
    const bCanonical = b.matched_label === b.term.pref_label ? 1 : 0;
    if (bCanonical !== aCanonical) return bCanonical - aCanonical;
    return a.start - b.start;
  });

  const accepted: TermHit[] = [];
  for (const cand of prioritized) {
    const hasOverlap = accepted.some(
      (ex) => cand.start < ex.end && cand.end > ex.start,
    );
    if (!hasOverlap) {
      accepted.push(cand);
    }
  }
  return accepted.sort((a, b) => a.start - b.start);
}

export function TermbaseView() {
  const [bundle, setBundle] = useState<TermbaseBundleDto | null>(null);
  const [editing, setEditing] = useState<TermEntry | null>(null);
  const [origSlug, setOrigSlug] = useState<string | null>(null);
  const [aliasesText, setAliasesText] = useState("");
  const [showExtendedRoles, setShowExtendedRoles] = useState(false);

  const [termQuery, setTermQuery] = useState("");
  const [statusFilter, setStatusFilter] = useState<string>("all");
  const [layerFilter, setLayerFilter] = useState<string>("all");
  const [expandedSlug, setExpandedSlug] = useState<string | null>(null);

  const [scanInput, setScanInput] = useState("");
  const [scannedSnapshot, setScannedSnapshot] = useState("");
  const [scanHits, setScanHits] = useState<TermHit[]>([]);
  const [scanDone, setScanDone] = useState(false);
  const [outboundTask, setOutboundTask] = useState<
    "ambiguity" | "lookup" | null
  >(null);
  const [outboundReport, setOutboundReport] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = () => {
    desktopApi
      .loadTermbase()
      .then((res) => setBundle(res))
      .catch((err) => setError(String(err)));
  };

  useEffect(() => {
    load();
  }, []);

  const openEditor = (entry?: TermEntry) => {
    const target: TermEntry = entry
      ? {
          ...entry,
          alt_labels: [...(entry.alt_labels || [])],
          renderings: { ...(entry.renderings || {}) },
          misconceptions: (entry.misconceptions || []).map((m) => ({ ...m })),
        }
      : {
          ...EMPTY_TERM,
          renderings: {},
          misconceptions: [],
        };
    setEditing(target);
    setOrigSlug(entry ? entry.slug : null);
    setAliasesText((target.alt_labels || []).join("、"));
    setShowExtendedRoles(
      Boolean(target.renderings?.art || target.renderings?.audio),
    );
    setError(null);
  };

  const handleSaveEntry = async () => {
    if (!editing) return;
    setError(null);

    const cleanedRenderings: Record<string, string> = {};
    for (const [k, v] of Object.entries(editing.renderings || {})) {
      const trimmed = (v || "").trim();
      if (trimmed) {
        cleanedRenderings[k] = trimmed;
      }
    }

    const cleanedMisconceptions: Misconception[] = [];
    for (const m of editing.misconceptions || []) {
      const wrong = (m.wrong || "").trim();
      const actual = (m.actual || "").trim();
      if (!wrong && !actual) continue;
      if (!wrong) {
        setError("常见误解条目中的「误解表述」不能为空");
        return;
      }
      cleanedMisconceptions.push({
        role: (m.role || "").trim(),
        wrong,
        actual,
      });
    }

    const next: TermEntry = {
      ...editing,
      slug: editing.slug.trim(),
      pref_label: editing.pref_label.trim(),
      term_en: editing.term_en.trim(),
      alt_labels: aliasesText
        .split(/[,，、]/)
        .map((s) => s.trim())
        .filter(Boolean),
      renderings: cleanedRenderings,
      misconceptions: cleanedMisconceptions,
    };
    try {
      const updated = await desktopApi.saveTermbaseEntry(next, origSlug);
      setBundle(updated);
      setExpandedSlug(next.slug);
      setEditing(null);
    } catch (err) {
      setError(String(err));
    }
  };

  const handleOfflineScan = async () => {
    setError(null);
    try {
      const text = scanInput;
      const hits = await desktopApi.scanTextTerms(text, false);
      setScannedSnapshot(text);
      setScanHits(hits);
      setScanDone(true);
    } catch (err) {
      setError(String(err));
    }
  };

  const dedupedHits = useMemo(
    () => dedupeOverlappingTermHits(scanHits),
    [scanHits],
  );

  // Build inline highlighted segments using Unicode scalar indices (`Array.from`)
  const highlightedSegments = useMemo(() => {
    if (!scanDone || !scannedSnapshot) return [];
    const chars = Array.from(scannedSnapshot);
    if (dedupedHits.length === 0) {
      return [{ kind: "plain" as const, text: scannedSnapshot }];
    }
    const segs: (
      | { kind: "plain"; text: string }
      | { kind: "hit"; text: string; hit: TermHit }
    )[] = [];
    let cursor = 0;
    for (const h of dedupedHits) {
      const st = Math.max(cursor, Math.min(chars.length, h.start));
      const en = Math.max(st, Math.min(chars.length, h.end));
      if (st > cursor) {
        segs.push({
          kind: "plain",
          text: chars.slice(cursor, st).join(""),
        });
      }
      if (en > st) {
        segs.push({
          kind: "hit",
          text: chars.slice(st, en).join(""),
          hit: h,
        });
      }
      cursor = en;
    }
    if (cursor < chars.length) {
      segs.push({
        kind: "plain",
        text: chars.slice(cursor).join(""),
      });
    }
    return segs;
  }, [scanDone, scannedSnapshot, dedupedHits]);

  const allTerms = bundle?.termbase.terms || [];

  const statusCounts = useMemo(() => {
    const c = { all: allTerms.length, active: 0, draft: 0, deprecated: 0 };
    for (const t of allTerms) {
      if (t.status === "active") c.active += 1;
      else if (t.status === "draft") c.draft += 1;
      else if (t.status === "deprecated") c.deprecated += 1;
    }
    return c;
  }, [allTerms]);

  const layerCounts = useMemo(() => {
    const c = {
      all: allTerms.length,
      mechanics: 0,
      dynamics: 0,
      aesthetics: 0,
    };
    for (const t of allTerms) {
      if (t.mda_layer === "mechanics") c.mechanics += 1;
      else if (t.mda_layer === "dynamics") c.dynamics += 1;
      else if (t.mda_layer === "aesthetics") c.aesthetics += 1;
    }
    return c;
  }, [allTerms]);

  const filteredTerms = useMemo(() => {
    const q = termQuery.trim().toLowerCase();
    return allTerms.filter((t) => {
      if (statusFilter !== "all" && t.status !== statusFilter) return false;
      if (layerFilter !== "all" && t.mda_layer !== layerFilter) return false;
      if (!q) return true;
      const inBasic =
        t.pref_label.toLowerCase().includes(q) ||
        (t.term_en || "").toLowerCase().includes(q) ||
        t.slug.toLowerCase().includes(q) ||
        (t.definition || "").toLowerCase().includes(q) ||
        (t.alt_labels || []).some((a) => a.toLowerCase().includes(q));
      if (inBasic) return true;
      const inRend = Object.values(t.renderings || {}).some((v) =>
        v.toLowerCase().includes(q),
      );
      if (inRend) return true;
      return (t.misconceptions || []).some(
        (m) =>
          m.wrong.toLowerCase().includes(q) ||
          m.actual.toLowerCase().includes(q),
      );
    });
  }, [allTerms, termQuery, statusFilter, layerFilter]);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      {/* Header */}
      <div
        className="card"
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 12,
          flexWrap: "wrap",
        }}
      >
        <div>
          <h2 style={{ margin: 0, fontSize: 16 }}>术语库与概念对齐工作台</h2>
          <div
            style={{
              fontSize: 12,
              color: "var(--fg-secondary)",
              marginTop: 3,
              display: "flex",
              gap: 14,
              flexWrap: "wrap",
            }}
          >
            <span title={bundle?.path || undefined}>
              本地存储：
              <span className="tcer-mono">
                {bundle?.path ? prettifyHomePath(bundle.path) : "-"}
              </span>
            </span>
            <span className="tcer-num">共 {allTerms.length} 个标准词条</span>
          </div>
        </div>
        <div style={{ display: "flex", gap: 8 }}>
          <button
            type="button"
            className="btn"
            onClick={async () => {
              const res = await desktopApi.exportTermbaseMarkdown();
              triggerBrowserDownload(res.filename, res.mime_type, res.content);
              notifyToast("已导出术语库 Markdown", "success");
            }}
          >
            导出 Markdown 术语表
          </button>
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => openEditor()}
            style={{ display: "inline-flex", alignItems: "center", gap: 5 }}
          >
            <Plus size={14} />
            <span>新建术语词条</span>
          </button>
        </div>
      </div>

      {error && (
        <div
          className="card"
          style={{ borderColor: "rgba(239,68,68,0.45)", color: "#fca5a5" }}
        >
          {error}
        </div>
      )}

      {bundle?.termbase.errors && bundle.termbase.errors.length > 0 && (
        <div
          className="card"
          style={{
            borderColor: "rgba(245, 158, 11, 0.4)",
            color: "#fde68a",
            fontSize: 12,
          }}
        >
          词条格式校验提示：{bundle.termbase.errors.join("；")}
        </div>
      )}

      {/* Offline Term Scanner & Inline Highlighted Text Preview */}
      <div className="card">
        <div className="card-header">
          <h3 className="card-title">文本术语检测与反向查词</h3>
          <Badge tone="neutral">最长跨度去重匹配</Badge>
        </div>
        <textarea
          className="textarea"
          style={{ width: "100%", marginBottom: 8 }}
          placeholder="粘贴需求描述、提问内容或文档片段，检测标准术语、别名替换建议或按语义反向查词…"
          value={scanInput}
          onChange={(e) => {
            setScanInput(e.target.value);
            setScanDone(false);
          }}
        />
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          <button
            type="button"
            className="btn btn-primary"
            disabled={!scanInput.trim()}
            onClick={handleOfflineScan}
          >
            本地术语扫描
          </button>
          <button
            type="button"
            className="btn btn-orch"
            disabled={!scanInput.trim()}
            onClick={() => setOutboundTask("ambiguity")}
          >
            Jev 术语歧义扫描（需确认外发）
          </button>
          <button
            type="button"
            className="btn btn-orch"
            disabled={!scanInput.trim()}
            onClick={() => setOutboundTask("lookup")}
          >
            Jev 反向概念查词（需确认外发）
          </button>
        </div>

        {scanDone && (
          <div
            style={{
              marginTop: 12,
              display: "flex",
              flexDirection: "column",
              gap: 10,
            }}
          >
            {dedupedHits.length === 0 ? (
              <span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                未在当前文本中检测到已收录的标准术语或别名。
              </span>
            ) : (
              <>
                <div
                  style={{
                    padding: "10px 12px",
                    borderRadius: 7,
                    background: "var(--bg-1)",
                    border: "1px solid var(--border-subtle)",
                    fontSize: 13,
                    lineHeight: 1.75,
                    whiteSpace: "pre-wrap",
                  }}
                >
                  <div
                    style={{
                      fontSize: 11,
                      color: "var(--fg-muted)",
                      marginBottom: 6,
                    }}
                  >
                    原文内联标注预览（绿色 = 标准术语直击，琥珀 = 别名命中建议归一）：
                  </div>
                  {highlightedSegments.map((seg, idx) => {
                    if (seg.kind === "plain") {
                      return (
                        <React.Fragment key={idx}>{seg.text}</React.Fragment>
                      );
                    }
                    const isCanonical =
                      seg.hit.matched_label === seg.hit.term.pref_label;
                    return (
                      <mark
                        key={idx}
                        title={`标准术语：${seg.hit.term.pref_label} | 定义：${seg.hit.term.definition || "暂无定义"}`}
                        style={{
                          padding: "1px 5px",
                          margin: "0 1px",
                          borderRadius: 4,
                          background: isCanonical
                            ? "rgba(34, 197, 94, 0.18)"
                            : "rgba(245, 158, 11, 0.2)",
                          color: isCanonical ? "#86efac" : "#fde68a",
                          borderBottom: isCanonical
                            ? "1.5px solid #22c55e"
                            : "1.5px dashed #f59e0b",
                          cursor: "help",
                        }}
                      >
                        {seg.text}
                        {!isCanonical && (
                          <span style={{ fontSize: 11, opacity: 0.9 }}>
                            {" "}
                            标准：{seg.hit.term.pref_label}
                          </span>
                        )}
                      </mark>
                    );
                  })}
                </div>

                <div
                  style={{
                    display: "flex",
                    gap: 6,
                    flexWrap: "wrap",
                    alignItems: "center",
                  }}
                >
                  {dedupedHits.map((h, i) => {
                    const isCanonical = h.matched_label === h.term.pref_label;
                    return (
                      <Badge
                        key={`${h.term.slug}-${h.start}-${i}`}
                        tone={isCanonical ? "success" : "warn"}
                        title={`概念标识：${h.term.slug}${h.term.definition ? ` — ${h.term.definition}` : ""}`}
                      >
                        {isCanonical
                          ? `标准术语「${h.term.pref_label}」`
                          : `别名「${h.matched_label}」对应标准术语「${h.term.pref_label}」`}
                      </Badge>
                    );
                  })}
                </div>
              </>
            )}
          </div>
        )}

        {outboundReport && (
          <div style={{ marginTop: 12 }}>
            <MarkdownBlock text={outboundReport} />
          </div>
        )}
      </div>

      {/* Filter Bar & Term Directory Table */}
      <div className="data-table-wrap">
        <div
          style={{
            padding: "10px 14px",
            borderBottom: "1px solid var(--border-subtle)",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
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
            <div className="pill-strip">
              {(
                [
                  ["all", "全部状态", statusCounts.all],
                  ["active", "生效", statusCounts.active],
                  ["draft", "草稿", statusCounts.draft],
                  ["deprecated", "已废弃", statusCounts.deprecated],
                ] as [string, string, number][]
              )
                .filter(([k, , cnt]) => k === "all" || cnt > 0)
                .map(([k, lbl, cnt]) => (
                  <button
                    key={`st-${k}`}
                    type="button"
                    className={`pill-btn ${statusFilter === k ? "pill-btn-active" : ""}`}
                    onClick={() => setStatusFilter(k)}
                  >
                    <span>{lbl}</span>
                    <span className="pill-count tcer-num">{cnt}</span>
                  </button>
                ))}
            </div>

            <div className="pill-strip">
              {(
                [
                  ["all", "全部层级", layerCounts.all],
                  ["mechanics", "机制层", layerCounts.mechanics],
                  ["dynamics", "动态层", layerCounts.dynamics],
                  ["aesthetics", "体验层", layerCounts.aesthetics],
                ] as [string, string, number][]
              )
                .filter(([k, , cnt]) => k === "all" || cnt > 0)
                .map(([k, lbl, cnt]) => (
                  <button
                    key={`ly-${k}`}
                    type="button"
                    className={`pill-btn ${layerFilter === k ? "pill-btn-active" : ""}`}
                    onClick={() => setLayerFilter(k)}
                  >
                    <span>{lbl}</span>
                    <span className="pill-count tcer-num">{cnt}</span>
                  </button>
                ))}
            </div>
          </div>

          <div style={{ position: "relative" }}>
            <input
              type="search"
              className="input"
              placeholder="搜术语、别名、角色译本或误解…"
              style={{ width: 240, padding: "4.5px 10px" }}
              value={termQuery}
              onChange={(e) => setTermQuery(e.target.value)}
            />
          </div>
        </div>

        {!bundle || allTerms.length === 0 ? (
          <div style={{ padding: 28 }}>
            <EmptyState
              title="术语库暂无词条"
              description="建立统一的标准中文术语、跨职能角色译本与常见误解正本清源，可有效消除人与 AI 协作中的概念漂移。"
            />
          </div>
        ) : filteredTerms.length === 0 ? (
          <div style={{ padding: 24 }}>
            <EmptyState title="未找到匹配筛选条件的术语词条" />
          </div>
        ) : (
          <table className="data-table">
            <thead>
              <tr>
                <th>标准术语</th>
                <th>常见别名</th>
                <th>架构层级</th>
                <th>状态</th>
                <th>核心定义</th>
                <th>译本与正源</th>
                <th>操作</th>
              </tr>
            </thead>
            <tbody>
              {filteredTerms.map((t) => {
                const isExp = expandedSlug === t.slug;
                const rendEntries = Object.entries(t.renderings || {}).filter(
                  ([, v]) => Boolean(v && v.trim()),
                );
                const miscList = t.misconceptions || [];
                const hasDetails =
                  rendEntries.length > 0 ||
                  miscList.length > 0 ||
                  Boolean(t.notes);

                return (
                  <React.Fragment key={t.slug}>
                    <tr
                      style={{
                        cursor: "pointer",
                        background: isExp ? "var(--bg-active)" : undefined,
                      }}
                      title={`概念标识：${t.slug}${t.owner ? ` | 负责人：${t.owner}` : ""}`}
                      onClick={() =>
                        setExpandedSlug(isExp ? null : t.slug)
                      }
                    >
                      <td>
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 5,
                            fontWeight: 650,
                          }}
                        >
                          {isExp ? (
                            <ChevronDown size={13} />
                          ) : (
                            <ChevronRight size={13} />
                          )}
                          <span>{t.pref_label}</span>
                        </div>
                        {(t.term_en || t.owner) && (
                          <div
                            style={{
                              fontSize: 11,
                              color: "var(--fg-muted)",
                              paddingLeft: 18,
                            }}
                          >
                            {[t.term_en, t.owner ? `负责：${t.owner}` : ""]
                              .filter(Boolean)
                              .join(" / ")}
                          </div>
                        )}
                      </td>
                      <td>{(t.alt_labels || []).join("、") || "-"}</td>
                      <td>
                        <Badge tone="neutral">
                          {mdaLayerLabel(t.mda_layer)}
                        </Badge>
                      </td>
                      <td>
                        <Badge
                          tone={
                            t.status === "active"
                              ? "success"
                              : t.status === "deprecated"
                                ? "danger"
                                : "warn"
                          }
                        >
                          {termStatusLabel(t.status)}
                        </Badge>
                      </td>
                      <td style={{ maxWidth: 340 }}>{t.definition || "-"}</td>
                      <td>
                        <div
                          style={{
                            display: "flex",
                            gap: 5,
                            flexWrap: "wrap",
                          }}
                        >
                          {rendEntries.length > 0 && (
                            <Badge tone="native">
                              跨职能译本 {rendEntries.length}
                            </Badge>
                          )}
                          {miscList.length > 0 && (
                            <Badge tone="warn">
                              误解辨析 {miscList.length}
                            </Badge>
                          )}
                          {!hasDetails && (
                            <span
                              style={{
                                fontSize: 11.5,
                                color: "var(--fg-muted)",
                              }}
                            >
                              点击补充
                            </span>
                          )}
                        </div>
                      </td>
                      <td onClick={(e) => e.stopPropagation()}>
                        <div style={{ display: "flex", gap: 6 }}>
                          <button
                            type="button"
                            className="btn btn-sm"
                            onClick={() => openEditor(t)}
                          >
                            编辑
                          </button>
                          <button
                            type="button"
                            className="btn btn-sm btn-danger"
                            onClick={async () => {
                              const next =
                                await desktopApi.deleteTermbaseEntry(t.slug);
                              setBundle(next);
                            }}
                          >
                            删除
                          </button>
                        </div>
                      </td>
                    </tr>

                    {isExp && (
                      <tr>
                        <td
                          colSpan={7}
                          style={{
                            background: "rgba(11, 13, 18, 0.68)",
                            padding: "14px 18px",
                          }}
                        >
                          <div
                            style={{
                              display: "flex",
                              flexDirection: "column",
                              gap: 12,
                            }}
                          >
                            <div
                              style={{
                                display: "flex",
                                alignItems: "center",
                                justifyContent: "space-between",
                                gap: 10,
                                flexWrap: "wrap",
                                fontSize: 12,
                                color: "var(--fg-secondary)",
                              }}
                            >
                              <span>
                                内部唯一标识：
                                <span className="tcer-mono" style={{ marginLeft: 4 }}>
                                  {t.slug}
                                </span>
                                {t.notes ? ` | 边界备注：${t.notes}` : ""}
                              </span>
                              <button
                                type="button"
                                className="btn btn-sm btn-primary"
                                onClick={() => openEditor(t)}
                              >
                                编辑跨职能译本与误解辨析
                              </button>
                            </div>

                            <div
                              style={{
                                display: "grid",
                                gridTemplateColumns:
                                  "repeat(auto-fit, minmax(300px, 1fr))",
                                gap: 12,
                              }}
                            >
                              {/* Cross-functional renderings */}
                              <div className="card" style={{ padding: "11px 14px" }}>
                                <div
                                  style={{
                                    display: "flex",
                                    alignItems: "center",
                                    gap: 6,
                                    fontWeight: 650,
                                    fontSize: 12.5,
                                    marginBottom: 8,
                                  }}
                                >
                                  <span>跨职能角色译本</span>
                                  <Badge tone="neutral">{rendEntries.length}</Badge>
                                </div>
                                {rendEntries.length === 0 ? (
                                  <div
                                    style={{
                                      fontSize: 12,
                                      color: "var(--fg-muted)",
                                    }}
                                  >
                                    暂未录入跨职能译本，点击右上角「编辑」可补充工程、产品、设计、管理视角阐释。
                                  </div>
                                ) : (
                                  <div
                                    style={{
                                      display: "flex",
                                      flexDirection: "column",
                                      gap: 7,
                                    }}
                                  >
                                    {rendEntries.map(([rk, rv]) => (
                                      <div
                                        key={rk}
                                        style={{
                                          padding: "8px 11px",
                                          borderRadius: 7,
                                          background: "var(--bg-1)",
                                          border:
                                            "1px solid var(--border-subtle)",
                                          fontSize: 12.5,
                                        }}
                                      >
                                        <div
                                          style={{
                                            fontWeight: 600,
                                            color: "#93c5fd",
                                            marginBottom: 2,
                                          }}
                                        >
                                          {roleDisplayName(rk)}
                                        </div>
                                        <div style={{ color: "var(--fg-primary)" }}>
                                          {rv}
                                        </div>
                                      </div>
                                    ))}
                                  </div>
                                )}
                              </div>

                              {/* Misconceptions & ground truth */}
                              <div className="card" style={{ padding: "11px 14px" }}>
                                <div
                                  style={{
                                    display: "flex",
                                    alignItems: "center",
                                    gap: 6,
                                    fontWeight: 650,
                                    fontSize: 12.5,
                                    marginBottom: 8,
                                  }}
                                >
                                  <span>常见误解与正本清源</span>
                                  <Badge tone="neutral">{miscList.length}</Badge>
                                </div>
                                {miscList.length === 0 ? (
                                  <div
                                    style={{
                                      fontSize: 12,
                                      color: "var(--fg-muted)",
                                    }}
                                  >
                                    暂未录入常见误解边界，点击右上角「编辑」可添加易混误区与权威口径对比。
                                  </div>
                                ) : (
                                  <div
                                    style={{
                                      display: "flex",
                                      flexDirection: "column",
                                      gap: 8,
                                    }}
                                  >
                                    {miscList.map((m, mi) => (
                                      <div
                                        key={mi}
                                        style={{
                                          padding: "8px 10px",
                                          borderRadius: 6,
                                          background: "var(--bg-1)",
                                          border:
                                            "1px solid var(--border-subtle)",
                                          fontSize: 12,
                                          display: "flex",
                                          flexDirection: "column",
                                          gap: 4,
                                        }}
                                      >
                                        <div
                                          style={{
                                            display: "flex",
                                            alignItems: "center",
                                            justifyContent: "space-between",
                                          }}
                                        >
                                          <Badge tone="neutral">
                                            {roleDisplayName(m.role)}
                                          </Badge>
                                        </div>
                                        <div
                                          style={{
                                            color: "#fca5a5",
                                          }}
                                        >
                                          误解：{m.wrong}
                                        </div>
                                        {m.actual && (
                                          <div
                                            style={{
                                              color: "#86efac",
                                            }}
                                          >
                                            正源：{m.actual}
                                          </div>
                                        )}
                                      </div>
                                    ))}
                                  </div>
                                )}
                              </div>
                            </div>
                          </div>
                        </td>
                      </tr>
                    )}
                  </React.Fragment>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      {/* Term Editor Modal (Full Renderings & Misconceptions Editor) */}
      <Modal
        open={editing !== null}
        large
        title={
          origSlug && editing
            ? `编辑标准术语：${editing.pref_label || origSlug}`
            : "新建标准术语词条"
        }
        onClose={() => setEditing(null)}
        footer={
          <>
            <button
              type="button"
              className="btn"
              onClick={() => setEditing(null)}
            >
              取消
            </button>
            <button
              type="button"
              className="btn btn-primary"
              onClick={handleSaveEntry}
            >
              保存词条
            </button>
          </>
        }
      >
        {editing && (
          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div
              style={{
                display: "grid",
                gridTemplateColumns: "1.2fr 1fr 1fr",
                gap: 10,
              }}
            >
              <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span>标准中文术语（必填）</span>
                <input
                  className="input"
                  placeholder="例如 自返工率"
                  value={editing.pref_label}
                  onChange={(e) =>
                    setEditing({ ...editing, pref_label: e.target.value })
                  }
                />
              </label>
              <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span>内部标识（小写字母与连字符）</span>
                <input
                  className="input tcer-mono"
                  placeholder="例如 self-rework-rate"
                  value={editing.slug}
                  onChange={(e) =>
                    setEditing({ ...editing, slug: e.target.value })
                  }
                />
              </label>
              <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span>英文对照（可选）</span>
                <input
                  className="input"
                  placeholder="例如 Self-Rework Rate"
                  value={editing.term_en}
                  onChange={(e) =>
                    setEditing({ ...editing, term_en: e.target.value })
                  }
                />
              </label>
            </div>

            <div
              style={{
                display: "grid",
                gridTemplateColumns: "1fr 1fr 1fr",
                gap: 10,
              }}
            >
              <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span>词条状态</span>
                <select
                  className="select"
                  value={editing.status}
                  onChange={(e) =>
                    setEditing({ ...editing, status: e.target.value })
                  }
                >
                  <option value="active">生效</option>
                  <option value="draft">草稿</option>
                  <option value="deprecated">已废弃</option>
                </select>
              </label>
              <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span>架构层级</span>
                <select
                  className="select"
                  value={editing.mda_layer}
                  onChange={(e) =>
                    setEditing({ ...editing, mda_layer: e.target.value })
                  }
                >
                  <option value="mechanics">机制层</option>
                  <option value="dynamics">动态层</option>
                  <option value="aesthetics">体验层</option>
                  <option value="">通用层</option>
                </select>
              </label>
              <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span>概念负责人</span>
                <input
                  className="input"
                  placeholder="例如 核心架构组"
                  value={editing.owner}
                  onChange={(e) =>
                    setEditing({ ...editing, owner: e.target.value })
                  }
                />
              </label>
            </div>

            <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span>常见别名列表（顿号或逗号分隔）</span>
              <input
                className="input"
                placeholder="例如 回炉率、重写占比"
                value={aliasesText}
                onChange={(e) => setAliasesText(e.target.value)}
              />
            </label>

            <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span>权威核心定义</span>
              <textarea
                className="textarea"
                rows={2}
                value={editing.definition}
                onChange={(e) =>
                  setEditing({ ...editing, definition: e.target.value })
                }
              />
            </label>

            {/* Cross-Functional Renderings Editor */}
            <div
              className="card"
              style={{
                background: "var(--bg-1)",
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
                  gap: 8,
                }}
              >
                <span style={{ fontWeight: 650, fontSize: 13 }}>
                  跨职能译本（工程 / 产品 / 设计 / 管理验收）
                </span>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => setShowExtendedRoles((v) => !v)}
                >
                  {showExtendedRoles ? "收起美术与音频译本" : "展开美术与音频译本"}
                </button>
              </div>

              <div
                style={{
                  display: "grid",
                  gridTemplateColumns: "repeat(auto-fit, minmax(260px, 1fr))",
                  gap: 10,
                }}
              >
                {PRIMARY_RENDERING_ROLES.map((r) => (
                  <label
                    key={r.key}
                    style={{ display: "flex", flexDirection: "column", gap: 4 }}
                  >
                    <span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                      {r.label}
                    </span>
                    <textarea
                      className="textarea"
                      rows={2}
                      placeholder={r.placeholder}
                      value={editing.renderings?.[r.key] ?? ""}
                      onChange={(e) =>
                        setEditing({
                          ...editing,
                          renderings: {
                            ...(editing.renderings || {}),
                            [r.key]: e.target.value,
                          },
                        })
                      }
                    />
                  </label>
                ))}

                {Object.keys(editing.renderings || {})
                  .filter(
                    (k) =>
                      !PRIMARY_RENDERING_ROLES.some((p) => p.key === k) &&
                      !EXTENDED_RENDERING_ROLES.some((p) => p.key === k),
                  )
                  .map((extraKey) => (
                    <label
                      key={extraKey}
                      style={{
                        display: "flex",
                        flexDirection: "column",
                        gap: 4,
                      }}
                    >
                      <span
                        style={{ fontSize: 12, color: "var(--fg-secondary)" }}
                      >
                        {roleDisplayName(extraKey)}视角
                      </span>
                      <textarea
                        className="textarea"
                        rows={2}
                        value={editing.renderings?.[extraKey] ?? ""}
                        onChange={(e) =>
                          setEditing({
                            ...editing,
                            renderings: {
                              ...(editing.renderings || {}),
                              [extraKey]: e.target.value,
                            },
                          })
                        }
                      />
                    </label>
                  ))}

                {showExtendedRoles &&
                  EXTENDED_RENDERING_ROLES.map((r) => (
                    <label
                      key={r.key}
                      style={{
                        display: "flex",
                        flexDirection: "column",
                        gap: 4,
                      }}
                    >
                      <span
                        style={{ fontSize: 12, color: "var(--fg-secondary)" }}
                      >
                        {r.label}
                      </span>
                      <textarea
                        className="textarea"
                        rows={2}
                        value={editing.renderings?.[r.key] ?? ""}
                        onChange={(e) =>
                          setEditing({
                            ...editing,
                            renderings: {
                              ...(editing.renderings || {}),
                              [r.key]: e.target.value,
                            },
                          })
                        }
                      />
                    </label>
                  ))}
              </div>
            </div>

            {/* Misconceptions Editor */}
            <div
              className="card"
              style={{
                background: "var(--bg-1)",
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
                  gap: 8,
                }}
              >
                <span
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 6,
                    fontWeight: 650,
                    fontSize: 13,
                  }}
                >
                  <span>常见误解与正本清源</span>
                  <Badge tone="neutral">{(editing.misconceptions || []).length}</Badge>
                </span>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() =>
                    setEditing({
                      ...editing,
                      misconceptions: [
                        ...(editing.misconceptions || []),
                        { role: "", wrong: "", actual: "" },
                      ],
                    })
                  }
                  style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
                >
                  <Plus size={12} />
                  <span>新增误解辨析</span>
                </button>
              </div>

              {(editing.misconceptions || []).length === 0 ? (
                <div style={{ fontSize: 12, color: "var(--fg-muted)" }}>
                  记录团队或 AI 常犯的概念混淆（例如「把正常重构删行误算为返工」），明确正本清源边界。
                </div>
              ) : (
                <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                  {(editing.misconceptions || []).map((m, idx) => (
                    <div
                      key={idx}
                      style={{
                        display: "grid",
                        gridTemplateColumns: "130px 1fr 1fr auto",
                        gap: 8,
                        alignItems: "start",
                      }}
                    >
                      <select
                        className="select"
                        value={m.role}
                        onChange={(e) => {
                          const next = [...editing.misconceptions];
                          next[idx] = { ...m, role: e.target.value };
                          setEditing({ ...editing, misconceptions: next });
                        }}
                      >
                        <option value="">通用跨职能</option>
                        <option value="eng">工程研发</option>
                        <option value="designer">产品策划</option>
                        <option value="ux">交互设计</option>
                        <option value="qa">质量与管理</option>
                        <option value="art">视觉美术</option>
                        <option value="audio">音频设计</option>
                        {m.role &&
                          ![
                            "",
                            "eng",
                            "designer",
                            "ux",
                            "qa",
                            "art",
                            "audio",
                          ].includes(m.role) && (
                            <option value={m.role}>
                              {roleDisplayName(m.role)}
                            </option>
                          )}
                      </select>

                      <input
                        className="input"
                        placeholder="常见误解表述（必填）"
                        value={m.wrong}
                        onChange={(e) => {
                          const next = [...editing.misconceptions];
                          next[idx] = { ...m, wrong: e.target.value };
                          setEditing({ ...editing, misconceptions: next });
                        }}
                      />

                      <input
                        className="input"
                        placeholder="正本清源：真实口径与边界"
                        value={m.actual}
                        onChange={(e) => {
                          const next = [...editing.misconceptions];
                          next[idx] = { ...m, actual: e.target.value };
                          setEditing({ ...editing, misconceptions: next });
                        }}
                      />

                      <button
                        type="button"
                        className="btn btn-sm btn-danger"
                        title="移除此条误解"
                        onClick={() => {
                          const next = editing.misconceptions.filter(
                            (_, i) => i !== idx,
                          );
                          setEditing({ ...editing, misconceptions: next });
                        }}
                      >
                        <Trash2 size={13} />
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>

            <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span>补充说明与边界备注（可选）</span>
              <input
                className="input"
                value={editing.notes}
                onChange={(e) =>
                  setEditing({ ...editing, notes: e.target.value })
                }
              />
            </label>
          </div>
        )}
      </Modal>

      <OutboundConfirmModal
        open={outboundTask !== null}
        task={outboundTask ?? ""}
        sessionIndex={null}
        inputText={scanInput}
        onClose={() => setOutboundTask(null)}
        onCompleted={(res) => setOutboundReport(res.markdown)}
      />
    </div>
  );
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

export function ArtifactsView({
  onJumpToSession,
}: {
  onJumpToSession?: (
    source: string,
    projectHint: string,
    sessionId: string,
  ) => void;
} = {}) {
  const [items, setItems] = useState<Artifact[]>([]);
  const [loading, setLoading] = useState(false);
  const [search, setSearch] = useState("");
  const [sourceFilter, setSourceFilter] = useState<string>("all");
  const [kindFilter, setKindFilter] = useState<string>("all");
  const [sortBy, setSortBy] = useState<ArtifactSortField>("mtime");
  const [sortDir, setSortDir] = useState<"desc" | "asc">("desc");
  const [selected, setSelected] = useState<Artifact | null>(null);
  const [preview, setPreview] = useState<string>("");

  const handleSelect = async (a: Artifact) => {
    setSelected(a);
    if (a.count > 1) {
      setPreview(
        `# 系统运行归档目录\n\n- **目录路径**：\`${prettifyHomePath(a.path)}\`\n- **聚合文件数**：${a.count} 个文件\n- **合计大小**：${fmtBytes(a.size)}\n- **最近更新**：${fmtMtimeNs(a.mtime_ns)}\n\n该条目为自动折叠的运行时归档子目录，避免海量分块日志淹没核心设计文档。`,
      );
      return;
    }
    setPreview("正在读取产物内容…");
    try {
      const txt = await desktopApi.readArtifactPreview(a.path);
      setPreview(txt);
    } catch (err) {
      setPreview(`读取失败：${String(err)}`);
    }
  };

  const load = () => {
    setLoading(true);
    desktopApi
      .collectArtifacts()
      .then((extItems) => {
        setItems(extItems);
        if (extItems.length > 0 && !selected) {
          void handleSelect(extItems[0]);
        }
      })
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

  const selName = selected ? artifactFileName(selected.path) : "";
  const isMarkdownPreview =
    Boolean(selected && selected.count > 1) ||
    selName.toLowerCase().endsWith(".md");

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 14,
        height: "calc(100vh - 148px)",
        minHeight: 420,
        overflow: "hidden",
      }}
    >
      <div
        style={{
          display: "flex",
          flexDirection: "column",
          gap: 10,
          paddingBottom: 12,
          borderBottom: "1px solid var(--border-subtle)",
          flexShrink: 0,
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
          <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
            <span style={{ fontWeight: 650, fontSize: 15, color: "var(--fg-white)" }}>
              会话产物
            </span>
            <Badge tone="neutral">{items.length}</Badge>
            <span style={{ fontSize: 12.5, color: "var(--fg-muted)" }}>
              Antigravity brain、Claude 计划与协作工作流产出的本地文档
            </span>
          </div>
          <div style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}>
            <input
              type="search"
              className="input"
              placeholder="搜索文件名、项目或类型…"
              style={{ width: 220 }}
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
            <div className="pill-strip">
              <button
                type="button"
                className={`pill-btn ${sortBy === "mtime" ? "pill-btn-active" : ""}`}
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
                className={`pill-btn ${sortBy === "size" ? "pill-btn-active" : ""}`}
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
                className={`pill-btn ${sourceFilter === "all" ? "pill-btn-active" : ""}`}
                onClick={() => setSourceFilter("all")}
              >
                <span>全部来源</span>
                <span className="pill-count tcer-num">{items.length}</span>
              </button>
              {sourceOptions.map(([src, cnt]) => (
                <button
                  key={`src-${src}`}
                  type="button"
                  className={`pill-btn ${sourceFilter === src ? "pill-btn-active" : ""}`}
                  onClick={() => setSourceFilter(src)}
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
                className={`pill-btn ${kindFilter === "all" ? "pill-btn-active" : ""}`}
                onClick={() => setKindFilter("all")}
              >
                <span>全部类型</span>
              </button>
              {kindOptions.map(([k, cnt]) => (
                <button
                  key={`kind-${k}`}
                  type="button"
                  className={`pill-btn ${kindFilter === k ? "pill-btn-active" : ""}`}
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

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "minmax(370px, 1.05fr) minmax(380px, 1.35fr)",
          gap: 14,
          flex: 1,
          minHeight: 0,
          overflow: "hidden",
        }}
      >
        <div
          className="data-table-wrap"
          style={{ height: "100%", minHeight: 0, overflowY: "auto" }}
        >
          {filtered.length === 0 ? (
            <div style={{ padding: 24 }}>
              <EmptyState title="未发现匹配的本地会话产物文件" />
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th style={{ width: 42 }}>来源</th>
                  <th>产物文件与所属项目</th>
                  <th style={{ whiteSpace: "nowrap" }}>类型</th>
                  <th className="num" style={{ whiteSpace: "nowrap" }}>
                    更新时间
                  </th>
                  <th className="num" style={{ whiteSpace: "nowrap" }}>
                    大小
                  </th>
                </tr>
              </thead>
              <tbody>
                {filtered.map((a) => {
                  const fname = artifactFileName(a.path);
                  const effKind = effectiveArtifactKind(a);
                  const projInfo = prettifyArtifactProject(a.project);
                  const subLabel =
                    projInfo.display ||
                    a.session_title ||
                    (a.session_id ? a.session_id.slice(0, 12) : "-");
                  const hoverTip = [
                    projInfo.fullPathHint
                      ? `项目路径：${prettifyHomePath(projInfo.fullPathHint)}`
                      : "",
                    a.session_title ? `会话：${a.session_title}` : "",
                    `文件：${prettifyHomePath(a.path)}`,
                  ]
                    .filter(Boolean)
                    .join("\n");
                  const isSel = selected?.path === a.path;

                  return (
                    <tr
                      key={a.path}
                      style={{
                        cursor: "pointer",
                        background: isSel ? "var(--bg-active)" : undefined,
                      }}
                      title={hoverTip}
                      onClick={() => handleSelect(a)}
                    >
                      <td>
                        <SourceBadge source={a.source} iconOnly />
                      </td>
                      <td style={{ maxWidth: 230 }}>
                        <div
                          style={{
                            fontWeight: 600,
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                            display: "flex",
                            alignItems: "center",
                            gap: 6,
                          }}
                        >
                          <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                            {fname}
                          </span>
                          {a.count > 1 && (
                            <span
                              className="tcer-num"
                              style={{ fontSize: 11, color: "var(--fg-muted)", fontWeight: 500, flexShrink: 0 }}
                            >
                              {a.count} 项
                            </span>
                          )}
                        </div>
                        <div
                          style={{
                            fontSize: 11,
                            color: "var(--fg-muted)",
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {projInfo.display && a.session_title
                            ? `${projInfo.display} / ${a.session_title}`
                            : subLabel}
                        </div>
                      </td>
                      <td style={{ whiteSpace: "nowrap" }}>
                        <Badge tone={artifactKindTone(effKind)}>
                          {artifactKindLabel(effKind)}
                        </Badge>
                      </td>
                      <td
                        className="num tcer-num"
                        style={{
                          whiteSpace: "nowrap",
                          fontSize: 11.5,
                          color: "var(--fg-secondary)",
                        }}
                      >
                        {fmtMtimeNs(a.mtime_ns)}
                      </td>
                      <td
                        className="num tcer-num"
                        style={{ whiteSpace: "nowrap" }}
                      >
                        {fmtBytes(a.size)}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>

        <div className="card" style={{ height: "100%", minHeight: 0, overflowY: "auto" }}>
          {!selected ? (
            <EmptyState
              title="点击左侧产物条目即可实时预览内容"
              description="支持 Markdown 富排版渲染与代码全文一键复制。"
            />
          ) : (
            <div>
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 10,
                  marginBottom: 12,
                  paddingBottom: 10,
                  borderBottom: "1px solid var(--border-subtle)",
                }}
              >
                <div style={{ minWidth: 0 }}>
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: 8,
                      flexWrap: "wrap",
                    }}
                  >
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
              </div>
              {isMarkdownPreview ? (
                <MarkdownBlock text={preview} />
              ) : (
                <CodeBlock title={selName} code={preview} maxHeight={540} />
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

/* ==========================================================================
   3. Cross-Source Weekly Report & Saved AI Documents Archive
   ========================================================================== */

type WeeklyTopMode = "live" | "archive";
type WeeklyContentMode = "board" | "markdown";
type ArchiveSortField = "created_at" | "length";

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

export function WeeklyView({
  onOpenProject,
}: {
  onOpenProject?: (source: string, projectName: string) => void;
} = {}) {
  const [topMode, setTopMode] = useState<WeeklyTopMode>("live");
  const [savedReports, setSavedReports] = useState<SavedReportItem[]>([]);
  const [archiveLoading, setArchiveLoading] = useState(false);
  const [archiveSearch, setArchiveSearch] = useState("");
  const [archiveKindFilter, setArchiveKindFilter] = useState<string>("all");
  const [archiveSortBy, setArchiveSortBy] = useState<ArchiveSortField>("created_at");
  const [archiveSortDir, setArchiveSortDir] = useState<"desc" | "asc">("desc");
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
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [autoFallbackNotice, setAutoFallbackNotice] = useState<string | null>(
    null,
  );
  const initialAutoCheckedRef = useRef(false);
  const skipNextPresetEffectRef = useRef(false);

  const loadSavedReports = () => {
    setArchiveLoading(true);
    desktopApi
      .listSavedLlmReports()
      .then((rawReps) => {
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
      .catch(() => {})
      .finally(() => setArchiveLoading(false));
  };

  useEffect(() => {
    loadSavedReports();
  }, []);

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
    return [...list].sort((a, b) => {
      const va = archiveSortBy === "created_at" ? a.created_at : a.text.length;
      const vb = archiveSortBy === "created_at" ? b.created_at : b.text.length;
      return archiveSortDir === "desc" ? vb - va : va - vb;
    });
  }, [
    savedReports,
    archiveKindFilter,
    archiveSearch,
    archiveSortBy,
    archiveSortDir,
  ]);

  const activeSavedReport = useMemo(
    () =>
      filteredSavedReports.find((r) => r.id === selectedReportId) ??
      filteredSavedReports[0] ??
      null,
    [filteredSavedReports, selectedReportId],
  );

  const toggleArchiveSort = (field: ArchiveSortField) => {
    if (archiveSortBy === field) {
      setArchiveSortDir((d) => (d === "desc" ? "asc" : "desc"));
    } else {
      setArchiveSortBy(field);
      setArchiveSortDir("desc");
    }
  };

  const handleDeleteSavedReport = async (rep: SavedReportItem) => {
    try {
      const nextRaw = await desktopApi.deleteSavedLlmReport(rep.id);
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

  const generate = async () => {
    if (preset === "custom" && (!customSince || !customUntil)) {
      setError("请选择自定义区间的起始日期与结束日期");
      return;
    }
    setLoading(true);
    setError(null);
    setPolishedMd(null);
    setActiveDateFilter(null);
    try {
      let res = await desktopApi.collectWeekly({
        preset,
        workdayOnly,
        customSince,
        customUntil,
        source,
      });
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
          if (
            (lastRes.aggregate.total_sessions ?? 0) > 0 ||
            (lastRes.aggregate.project_summaries?.length ?? 0) > 0
          ) {
            skipNextPresetEffectRef.current = true;
            setPreset("last_week");
            setBundle(lastRes);
            setAutoFallbackNotice(
              "本周新周期（周六起算）尚无会话记录，已自动切换展示上一完整周报",
            );
            return;
          }
        }
      }

      setBundle(res);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    if (skipNextPresetEffectRef.current) {
      skipNextPresetEffectRef.current = false;
      return;
    }
    if (preset !== "custom") {
      generate();
    }
  }, [preset, workdayOnly, source]);

  const dedupeCost =
    bundle?.dedupe_cost ?? bundle?.aggregate.dedupe_cost ?? 0;
  const dedupeTokens =
    bundle?.dedupe_tokens ?? bundle?.aggregate.dedupe_tokens ?? 0;
  const dedupeNetLoc =
    bundle?.dedupe_net_loc ?? bundle?.aggregate.dedupe_net_loc ?? 0;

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
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 16,
        ...(topMode === "archive"
          ? {
              height: "calc(100vh - 148px)",
              minHeight: 420,
              overflow: "hidden",
            }
          : {}),
      }}
    >
      {/* Flattened Border-Bottom Top Mode Switcher + Contextual Controls */}
      <div
        style={{
          display: "flex",
          flexDirection: "column",
          gap: 10,
          paddingBottom: 12,
          borderBottom: "1px solid var(--border-subtle)",
          flexShrink: 0,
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
            <div
              style={{
                display: "flex",
                gap: 8,
                alignItems: "center",
                flexWrap: "wrap",
              }}
            >
              {(dedupeCost > 0 || dedupeTokens > 0) && (
                <Badge
                  tone="orch"
                  title="双平面强关联去重\n已扣除 T3 编排流与本地原生执行会话的重叠开销，杜绝双计"
                >
                  已去重 -${dedupeCost.toFixed(2)} {fmtTok(dedupeTokens)}
                  {dedupeNetLoc ? ` / ${dedupeNetLoc} 行` : ""}
                </Badge>
              )}
              {activeMd && (
                <>
                  <CopyButton text={activeMd} label="复制周报" />
                  <button
                    type="button"
                    className="btn"
                    onClick={() => {
                      triggerBrowserDownload(
                        `tcer-weekly-${bundle?.aggregate.since || "report"}.md`,
                        "text/markdown; charset=utf-8",
                        activeMd,
                      );
                      notifyToast("已下载周报 Markdown", "success");
                    }}
                  >
                    下载 Markdown
                  </button>
                </>
              )}
              <button
                type="button"
                className="btn btn-primary"
                disabled={!bundle || bundle.aggregate.total_sessions === 0}
                onClick={() => setConfirmOpen(true)}
                title="AI 归纳润色周报\n外发前需经明文载荷确认框审批，生成结果自动存入文档库"
                style={{ display: "inline-flex", alignItems: "center", gap: 5 }}
              >
                <Sparkles size={13} />
                <span>AI 润色周报</span>
              </button>
            </div>
          ) : (
            <div
              style={{
                display: "flex",
                gap: 8,
                alignItems: "center",
                flexWrap: "wrap",
              }}
            >
              <input
                type="search"
                className="input"
                placeholder="搜索标题、日期范围或正文…"
                style={{ width: 230 }}
                value={archiveSearch}
                onChange={(e) => setArchiveSearch(e.target.value)}
              />
              <div className="pill-strip">
                <button
                  type="button"
                  className={`pill-btn ${archiveSortBy === "created_at" ? "pill-btn-active" : ""}`}
                  onClick={() => toggleArchiveSort("created_at")}
                >
                  <Clock size={12} />
                  <span>生成时间</span>
                  {archiveSortBy === "created_at" &&
                    (archiveSortDir === "desc" ? (
                      <ArrowDown size={11} />
                    ) : (
                      <ArrowUp size={11} />
                    ))}
                </button>
                <button
                  type="button"
                  className={`pill-btn ${archiveSortBy === "length" ? "pill-btn-active" : ""}`}
                  onClick={() => toggleArchiveSort("length")}
                >
                  <FileText size={12} />
                  <span>字数篇幅</span>
                  {archiveSortBy === "length" &&
                    (archiveSortDir === "desc" ? (
                      <ArrowDown size={11} />
                    ) : (
                      <ArrowUp size={11} />
                    ))}
                </button>
              </div>
              <button
                type="button"
                className="btn btn-sm"
                disabled={archiveLoading}
                onClick={loadSavedReports}
                style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
              >
                <RefreshCw size={12} />
                <span>刷新</span>
              </button>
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
                  className={`pill-btn ${archiveKindFilter === "all" ? "pill-btn-active" : ""}`}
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
                    className={`pill-btn ${archiveKindFilter === k ? "pill-btn-active" : ""}`}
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

      {topMode === "archive" ? (
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "minmax(340px, 0.92fr) minmax(420px, 1.48fr)",
            gap: 14,
            flex: 1,
            minHeight: 0,
            overflow: "hidden",
          }}
        >
          <div
            className="data-table-wrap"
            style={{ height: "100%", minHeight: 0, overflowY: "auto" }}
          >
            {filteredSavedReports.length === 0 ? (
              <div style={{ padding: 24 }}>
                <EmptyState
                  title="暂无匹配的已存文档"
                  description="AI 润色周报、收敛分析、术语检测与交叉复核的结果会自动归档保存在本地。"
                />
              </div>
            ) : (
              <table className="data-table">
                <thead>
                  <tr>
                    <th>标题与统计范围</th>
                    <th style={{ whiteSpace: "nowrap" }}>类型</th>
                    <th className="num" style={{ whiteSpace: "nowrap" }}>
                      生成时间
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {filteredSavedReports.map((rep) => {
                    const isSel = activeSavedReport?.id === rep.id;
                    return (
                      <tr
                        key={rep.id}
                        style={{
                          cursor: "pointer",
                          background: isSel ? "var(--bg-active)" : undefined,
                        }}
                        onClick={() => setSelectedReportId(rep.id)}
                      >
                        <td style={{ maxWidth: 260 }}>
                          <div
                            style={{
                              fontWeight: 600,
                              color: isSel
                                ? "var(--fg-white)"
                                : "var(--fg-primary)",
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                            }}
                          >
                            {rep.title}
                          </div>
                          {(rep.scope || rep.cost_display) && (
                            <div
                              className="tcer-num"
                              style={{
                                fontSize: 11.5,
                                color: "var(--fg-muted)",
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                                whiteSpace: "nowrap",
                                marginTop: 2,
                              }}
                            >
                              {[rep.scope, rep.cost_display]
                                .filter(Boolean)
                                .join("  ")}
                            </div>
                          )}
                        </td>
                        <td style={{ whiteSpace: "nowrap" }}>
                          <Badge tone={savedReportKindTone(rep.kind)}>
                            {savedReportKindLabel(rep.kind)}
                          </Badge>
                        </td>
                        <td
                          className="num tcer-num"
                          style={{
                            whiteSpace: "nowrap",
                            fontSize: 12,
                            color: "var(--fg-secondary)",
                          }}
                        >
                          {fmtSavedReportTime(rep.created_at)}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            )}
          </div>

          <div className="card" style={{ height: "100%", minHeight: 0, overflowY: "auto" }}>
            {!activeSavedReport ? (
              <EmptyState title="点击左侧条目即可预览全文" />
            ) : (
              <div>
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 10,
                    marginBottom: 14,
                    paddingBottom: 12,
                    borderBottom: "1px solid var(--border-subtle)",
                    flexWrap: "wrap",
                  }}
                >
                  <div style={{ minWidth: 0 }}>
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        gap: 8,
                        flexWrap: "wrap",
                      }}
                    >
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
                      title="删除记录\n从本地文档库永久移除该条目"
                      onClick={() =>
                        void handleDeleteSavedReport(activeSavedReport)
                      }
                      style={{ color: "#fca5a5" }}
                    >
                      <Trash2 size={13} />
                    </button>
                  </div>
                </div>
                <MarkdownBlock text={activeSavedReport.text} />
              </div>
            )}
          </div>
        </div>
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
                dedupeCost > 0
                  ? `已扣跨源重叠 -$${dedupeCost.toFixed(2)} / 总 Token ${fmtTok(bundle.aggregate.total_tokens)}`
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
            <div
              style={{
                display: "grid",
                gridTemplateColumns: "minmax(340px, 1.25fr) minmax(320px, 1fr)",
                gap: 14,
              }}
            >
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
                      每日工程活跃节奏（点击单日柱条筛选下方项目）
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
                    gridTemplateColumns: `repeat(${Math.max(1, rhythmDays.length)}, minmax(0, 1fr))`,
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
                  label: "结构化项目看板",
                  badge: filteredProjects.length,
                },
                {
                  id: "markdown",
                  label: polishedMd ? "Markdown 报告（含润色）" : "Markdown 报告",
                },
              ]}
            />

            {contentMode === "markdown" && polishedMd && (
              <div className="pill-strip">
                <button
                  type="button"
                  className={`pill-btn ${!showRawMd ? "pill-btn-active" : ""}`}
                  onClick={() => setShowRawMd(false)}
                >
                  智能润色稿
                </button>
                <button
                  type="button"
                  className={`pill-btn ${showRawMd ? "pill-btn-active" : ""}`}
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
                      className="card"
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
        onClose={() => setConfirmOpen(false)}
        onCompleted={(res) => {
          setPolishedMd(res.markdown);
          setShowRawMd(false);
          setContentMode("markdown");
          loadSavedReports();
        }}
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

  useEffect(() => {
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
            disabled={uploading || previewLoading || !preview || !url.trim()}
            onClick={async () => {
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
                  expectedSha256: preview?.payload_sha256 ?? null,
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
                : "我已核验外发预览，确认上传"}
          </button>
        </>
      }
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div
          style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 10 }}
        >
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>团队服务端地址，例如 http://127.0.0.1:8890</span>
            <input
              className="input"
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
    <Modal open={open} title="导出指标报告与原始数据" onClose={onClose}>
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        {error && (
          <div className="card" style={{ borderColor: "rgba(239, 68, 68, 0.42)", color: "#fca5a5" }}>
            {error}
          </div>
        )}
        <div className="card">
          <div style={{ fontWeight: 600, marginBottom: 8 }}>项目级完整报告</div>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              className="btn btn-primary"
              disabled={exporting}
              onClick={() => runExport("project", "html")}
            >
              {exportingKey === "project:html" ? "正在导出 HTML…" : "导出 HTML 报告"}
            </button>
            <button
              type="button"
              className="btn"
              disabled={exporting}
              onClick={() => runExport("project", "csv")}
            >
              {exportingKey === "project:csv" ? "正在导出 CSV…" : "导出 CSV 表格"}
            </button>
            <button
              type="button"
              className="btn"
              disabled={exporting}
              onClick={() => runExport("project", "json")}
            >
              {exportingKey === "project:json" ? "正在导出 JSON…" : "导出 JSON 数据"}
            </button>
            <button
              type="button"
              className="btn"
              disabled={exporting}
              onClick={() => runExport("project", "md")}
            >
              {exportingKey === "project:md" ? "正在导出 Markdown…" : "导出 Markdown 摘要"}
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
                {exportingKey === "session:html" ? "正在导出 HTML…" : "单会话 HTML 报告"}
              </button>
              <button
                type="button"
                className="btn"
                disabled={exporting}
                onClick={() => runExport("session", "json")}
              >
                {exportingKey === "session:json" ? "正在导出 JSON…" : "单会话 JSON"}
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

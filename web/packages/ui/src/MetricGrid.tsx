import React, { useMemo, useState } from "react";
import {
  ArrowRight,
  Award,
  ChevronDown,
  ChevronRight,
  ChevronsDownUp,
  ChevronsUpDown,
  HelpCircle,
} from "lucide-react";
import {
  SourceIcon,
  VendorIcon,
  formatProviderLabel,
  shortenModelId,
} from "./BrandIcons";
import {
  Badge,
  KpiCard,
  Modal,
  copyToClipboardToast,
  openContextMenu,
} from "./primitives";
import type {
  ConceptNote,
  CrossSourceModelRow,
  MetricDef,
  MetricGroup,
  MetricSchemaBundle,
  ModelRowDto,
  ModelSwitchStats,
  ModelTransitionDto,
} from "./types";

function cleanMiddleDots(s: string | undefined | null): string {
  if (!s) return "";
  return s.replace(/\s*\u00b7\s*/g, " / ");
}

function compactModelCellDisplay(val: string, raw: number | null | undefined, fmt: string): string {
  const cleaned = cleanMiddleDots(val);
  if (!cleaned || cleaned === "-" || cleaned === "不适用") return cleaned;
  if (fmt === "money" || fmt === "pct" || cleaned.startsWith("$") || cleaned.endsWith("%")) {
    return cleaned;
  }
  // Compact large numbers with suffixes like `1,255,212/$` or `2,084,420` per AGENTS.md model compact display rule
  const numMatch = /^([+-]?\d[\d,]*)(?:\.(\d+))?(\s*.*)$/.exec(cleaned.trim());
  if (numMatch) {
    const numVal =
      raw !== null && raw !== undefined && Number.isFinite(raw)
        ? raw
        : Number(
            `${numMatch[1].replace(/,/g, "")}${numMatch[2] ? `.${numMatch[2]}` : ""}`,
          );
    const suffix = numMatch[3] || "";
    if (Number.isFinite(numVal)) {
      const abs = Math.abs(numVal);
      if (abs >= 1_000_000) {
        return `${(numVal / 1_000_000).toFixed(2)}M${suffix}`;
      }
      if (abs >= 10_000) {
        return `${(numVal / 1_000).toFixed(1)}K${suffix}`;
      }
      if (abs >= 1_000 && suffix.includes("/$")) {
        return `${(numVal / 1_000).toFixed(2)}K${suffix}`;
      }
    }
  }
  return cleaned;
}

function fmtCompactCount(v: number): string {
  if (!Number.isFinite(v)) return "-";
  const abs = Math.abs(v);
  if (abs >= 1_000_000) return `${(v / 1_000_000).toFixed(2)}M`;
  if (abs >= 1_000) return `${(v / 1_000).toFixed(1)}K`;
  return Math.round(v).toLocaleString();
}

function fmtModelUsd(v: number): string {
  const abs = Math.abs(v);
  if (abs === 0) return "$0.00";
  if (abs < 0.01) return `${v < 0 ? "-" : ""}$${abs.toFixed(4)}`;
  if (abs < 1) return `${v < 0 ? "-" : ""}$${abs.toFixed(3)}`;
  return `${v < 0 ? "-" : ""}$${abs.toFixed(2)}`;
}

interface HoveredMetricState {
  groupId: string;
  subgroupName?: string;
  metric: MetricDef;
  x: number;
  y: number;
}

export function buildMetricLookup(groups: MetricGroup[]): Record<string, MetricDef> {
  const map: Record<string, MetricDef> = {};
  for (const g of groups) {
    for (const m of g.metrics) {
      map[m.key] = m;
    }
    if (g.subgroups) {
      for (const sg of g.subgroups) {
        for (const m of sg.metrics) {
          map[m.key] = m;
        }
      }
    }
  }
  return map;
}

export function FeaturedKpiStrip({
  schema,
  displayValues,
}: {
  schema: MetricSchemaBundle;
  displayValues: Record<string, string>;
}) {
  const lookup = useMemo(() => buildMetricLookup(schema.groups), [schema.groups]);
  const keys =
    schema.featured_keys.length > 0
      ? schema.featured_keys
      : ["total_tokens", "chr", "net_loc", "cost", "tcer"];

  return (
    <div className="kpi-grid">
      {keys.map((k) => {
        const def = lookup[k];
        if (!def) return null;
        const val = cleanMiddleDots(displayValues[k] ?? "-");
        const cleanTip = cleanMiddleDots(def.tip);
        return (
          <KpiCard
            key={k}
            label={def.name}
            value={val}
            compound={def.level === "compound" || def.fmt === "money"}
            tip={`${cleanTip}${def.unit ? `（单位：${def.unit}）` : ""}`}
            badge={
              def.level === "compound" ? (
                <Badge tone="warn" title="含参考基准，仅供横向对照">
                  参考
                </Badge>
              ) : undefined
            }
          />
        );
      })}
    </div>
  );
}

export function MetricGrid({
  schema,
  displayValues,
  onSelectMetric,
  defaultBrief = true,
  collapsibleLedger = false,
  defaultLedgerOpen = false,
}: {
  schema: MetricSchemaBundle;
  displayValues: Record<string, string>;
  onSelectMetric?: (metric: MetricDef) => void;
  defaultBrief?: boolean;
  collapsibleLedger?: boolean;
  defaultLedgerOpen?: boolean;
}) {
  const [activeGroup, setActiveGroup] = useState<string>("all");
  const [search, setSearch] = useState<string>("");
  const [hideEmpty, setHideEmpty] = useState<boolean>(defaultBrief);
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>({});
  const [notesOpen, setNotesOpen] = useState<boolean>(false);
  const [hovered, setHovered] = useState<HoveredMetricState | null>(null);
  const [ledgerOpen, setLedgerOpen] = useState<boolean>(defaultLedgerOpen);

  const q = search.trim().toLowerCase();
  const isLedgerExpanded = !collapsibleLedger || ledgerOpen || q.length > 0;
  const approxSet = useMemo(() => new Set(schema.approx_keys), [schema.approx_keys]);

  const isEmptyVal = (val: string) =>
    !val || val === "-" || val === schema.unsupported_label || val === "不适用";

  const ledgerCounts = useMemo(() => {
    let total = 0;
    let active = 0;
    for (const g of schema.groups) {
      const ms =
        g.subgroups && g.subgroups.length > 0
          ? g.subgroups.flatMap((sg) => sg.metrics)
          : g.metrics;
      for (const m of ms) {
        total += 1;
        if (!isEmptyVal(displayValues[m.key] ?? "-")) {
          active += 1;
        }
      }
    }
    return { total, active };
  }, [schema.groups, schema.unsupported_label, displayValues]);

  // Flatten subgroups per doc/gui-notes.md §52 while retaining subgroup context for hover tooltips
  const filteredGroups = useMemo(() => {
    return schema.groups
      .filter((g) => activeGroup === "all" || g.id === activeGroup)
      .map((g) => {
        const matchMetric = (m: MetricDef) => {
          const val = displayValues[m.key] ?? "-";
          if (hideEmpty && isEmptyVal(val)) return false;
          if (!q) return true;
          return (
            m.name.toLowerCase().includes(q) ||
            m.key.toLowerCase().includes(q) ||
            m.tip.toLowerCase().includes(q)
          );
        };

        const taggedAll: { metric: MetricDef; subgroupName?: string }[] =
          g.subgroups && g.subgroups.length > 0
            ? g.subgroups.flatMap((sg) =>
                sg.metrics.map((m) => ({ metric: m, subgroupName: sg.name })),
              )
            : g.metrics.map((m) => ({ metric: m }));

        const activeCount = taggedAll.filter(
          ({ metric }) => !isEmptyVal(displayValues[metric.key] ?? "-"),
        ).length;

        const flatItems = taggedAll.filter(({ metric }) => matchMetric(metric));

        return {
          ...g,
          flatItems,
          totalCount: taggedAll.length,
          activeCount,
        };
      })
      .filter((g) => g.flatItems.length > 0);
  }, [schema.groups, activeGroup, q, hideEmpty, displayValues]);

  const allCollapsed = useMemo(
    () =>
      filteredGroups.length > 0 &&
      filteredGroups.every((g) => Boolean(collapsedGroups[g.id])),
    [filteredGroups, collapsedGroups],
  );

  const toggleAllCollapse = () => {
    if (allCollapsed) {
      setCollapsedGroups({});
    } else {
      const next: Record<string, boolean> = {};
      for (const g of schema.groups) next[g.id] = true;
      setCollapsedGroups(next);
    }
  };

  const toggleCollapse = (gid: string) => {
    setCollapsedGroups((prev) => ({ ...prev, [gid]: !prev[gid] }));
  };

  const handleTileHover = (
    e: React.PointerEvent<HTMLDivElement>,
    groupId: string,
    m: MetricDef,
    subgroupName?: string,
  ) => {
    const rect = e.currentTarget.getBoundingClientRect();
    setHovered({
      groupId,
      subgroupName,
      metric: m,
      x: rect.left + rect.width / 2,
      y: rect.top,
    });
  };

  const renderMetricCell = (
    groupId: string,
    m: MetricDef,
    subgroupName?: string,
  ) => {
    const rawVal = displayValues[m.key] ?? "-";
    const val = cleanMiddleDots(rawVal);
    const isNa = rawVal === schema.unsupported_label || rawVal === "不适用";
    const isDash = rawVal === "-";
    const isCompound = m.level === "compound";
    const isMoney = m.fmt === "money" && !isNa && !isDash;
    const isApprox = approxSet.has(m.key);
    const isModelsCell = m.key === "models" && !isNa && !isDash && val.length > 0;

    const modelTokens = isModelsCell
      ? val
          .split(/[,，]/)
          .map((s) => s.trim())
          .filter(Boolean)
      : [];

    return (
      <div
        key={m.key}
        className={`metric-cell ${isNa || isDash ? "metric-cell-dim" : ""}`}
        style={{
          cursor: onSelectMetric ? "pointer" : "default",
          gridColumn:
            isModelsCell && modelTokens.length >= 3 ? "span 2" : undefined,
        }}
        onPointerEnter={(e) => handleTileHover(e, groupId, m, subgroupName)}
        onPointerLeave={() =>
          setHovered((prev) => (prev?.metric.key === m.key ? null : prev))
        }
        onClick={() => onSelectMetric?.(m)}
        onContextMenu={(e) => {
          e.preventDefault();
          e.stopPropagation();
          const unitSuffix = m.unit ? ` ${cleanMiddleDots(m.unit)}` : "";
          const mdLine = `- **${m.name}**：\`${val}\`${unitSuffix}（${cleanMiddleDots(m.tip)}）`;
          openContextMenu(
            e.clientX,
            e.clientY,
            [
              {
                id: "copy-val",
                label: `复制指标数值 (${val})`,
                onSelect: () =>
                  copyToClipboardToast(val, `已复制 ${m.name}：${val}`),
              },
              {
                id: "copy-md",
                label: "复制 Markdown 指标与释义",
                onSelect: () =>
                  copyToClipboardToast(mdLine, `已复制 ${m.name} Markdown 摘要`),
              },
              {
                id: "copy-key",
                label: `复制字段标识 (${m.key})`,
                onSelect: () =>
                  copyToClipboardToast(m.key, `已复制字段标识 ${m.key}`),
              },
              { kind: "divider", id: "div-1" },
              {
                id: "open-notes",
                label: "查看计量概念与公式口径",
                tone: "accent",
                onSelect: () => setNotesOpen(true),
              },
            ],
            `${m.name} (${m.level === "compound" ? "参考基准" : "实测真值"})`,
          );
        }}
      >
        <div className="metric-cell-top">
          <span className="metric-cell-name">
            {m.name}
            {isApprox ? " ≈" : ""}
          </span>
          {m.unit && <span className="metric-cell-unit">{cleanMiddleDots(m.unit)}</span>}
        </div>
        {isModelsCell && modelTokens.length > 0 ? (
          <div className="metric-models-chips">
            {modelTokens.map((mod, idx) => (
              <span key={`${mod}-${idx}`} className="metric-model-pill" title={mod}>
                <VendorIcon model={mod} size={12} />
                <span>{mod === "..." || mod === "…" ? "…" : shortenModelId(mod)}</span>
              </span>
            ))}
          </div>
        ) : (
          <div
            className={`metric-cell-val ${
              isNa
                ? ""
                : isCompound
                  ? "metric-val-compound"
                  : isMoney
                    ? "metric-val-cost"
                    : "metric-val-basic"
            }`}
          >
            {isNa ? <span className="metric-val-na">{val}</span> : val}
          </div>
        )}
      </div>
    );
  };

  // Compute clamped floating tooltip coordinates
  const winW = typeof window !== "undefined" ? window.innerWidth : 1280;
  const tipWidth = 316;
  const clampedLeft = hovered
    ? Math.max(12, Math.min(winW - tipWidth - 12, hovered.x - tipWidth / 2))
    : 0;
  const showBelow = hovered ? hovered.y < 130 : false;

  const groupTabsEl = (
    <div className="seg-tabs" style={{ flexWrap: "wrap" }}>
      <button
        type="button"
        className={`seg-tab ${activeGroup === "all" ? "active" : ""}`}
        onClick={() => setActiveGroup("all")}
      >
        全部指标
      </button>
      {schema.groups.map((g) => (
        <button
          key={g.id}
          type="button"
          className={`seg-tab ${activeGroup === g.id ? "active" : ""}`}
          onClick={() => setActiveGroup(g.id)}
        >
          {cleanMiddleDots(g.name)}
        </button>
      ))}
    </div>
  );

  const ledgerBodyEl = (
    <div className="metric-groups-stack">
      {filteredGroups.length === 0 ? (
        <div
          style={{
            padding: "18px 14px",
            textAlign: "center",
            color: "var(--fg-muted)",
            fontSize: 12.5,
          }}
        >
          未找到匹配的指标项
        </div>
      ) : (
        filteredGroups.map((g) => {
          const isCollapsed = Boolean(collapsedGroups[g.id]);
          return (
            <div key={g.id} className="metric-group-card">
              <button
                type="button"
                className={`metric-group-header ${!isCollapsed ? "open" : ""}`}
                onClick={() => toggleCollapse(g.id)}
              >
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <span
                    style={{
                      color: "var(--fg-muted)",
                      display: "inline-flex",
                      alignItems: "center",
                    }}
                  >
                    {isCollapsed ? (
                      <ChevronRight size={13} />
                    ) : (
                      <ChevronDown size={13} />
                    )}
                  </span>
                  <span style={{ fontWeight: 600, fontSize: 12.5, color: "var(--fg-primary)" }}>
                    {cleanMiddleDots(g.name)}
                  </span>
                </div>
                <span
                  className="tcer-num"
                  style={{ fontSize: 11, color: "var(--fg-muted)" }}
                  title={`有效指标 ${g.activeCount} 项 / 共 ${g.totalCount} 项`}
                >
                  {g.activeCount}/{g.totalCount}
                </span>
              </button>

              {!isCollapsed && (
                <div className="metric-group-body">
                  <div className="metric-subgrid">
                    {g.flatItems.map(({ metric, subgroupName }) =>
                      renderMetricCell(g.id, metric, subgroupName),
                    )}
                  </div>
                </div>
              )}
            </div>
          );
        })
      )}
    </div>
  );

  return (
    <div className={`metric-matrix-section ${collapsibleLedger ? "forensic-ledger-shell" : ""}`}>
      {collapsibleLedger ? (
        <>
          <div className={`forensic-ledger-bar ${isLedgerExpanded ? "open" : ""}`}>
            <button
              type="button"
              className="forensic-ledger-toggle"
              onClick={() => {
                if (q.length > 0 && isLedgerExpanded && !ledgerOpen) {
                  setSearch("");
                  setLedgerOpen(false);
                } else {
                  setLedgerOpen((v) => !v);
                }
              }}
            >
              <span
                className="forensic-ledger-chevron"
                style={{ display: "inline-flex", alignItems: "center" }}
              >
                {isLedgerExpanded ? (
                  <ChevronDown size={13} />
                ) : (
                  <ChevronRight size={13} />
                )}
              </span>
              <span className="forensic-ledger-title">
                底层 {ledgerCounts.total} 项完整计量字典
              </span>
              <span
                className="forensic-ledger-count tcer-num"
                title="本地原始会话回放已采集的有效实测指标数 / 唯一真理源总指标数"
              >
                已采集 {ledgerCounts.active} / {ledgerCounts.total} 项
              </span>
            </button>

            <div className="forensic-ledger-actions">
              {isLedgerExpanded && (
                <div
                  className="pill-strip"
                  title="简要模式默认隐藏未触发或不适用的空项；全部模式展示完整 89 项指标槽位"
                >
                  <button
                    type="button"
                    className={`pill-btn ${hideEmpty ? "active" : ""}`}
                    onClick={() => setHideEmpty(true)}
                  >
                    简要
                  </button>
                  <button
                    type="button"
                    className={`pill-btn ${!hideEmpty ? "active" : ""}`}
                    onClick={() => setHideEmpty(false)}
                  >
                    全部
                  </button>
                </div>
              )}

              <input
                type="search"
                className="input"
                placeholder="搜底层指标…"
                title="输入指标名称、英文键名或口径关键词立即展开检索"
                style={{ width: 142, padding: "4px 8px", fontSize: 12, height: 26 }}
                value={search}
                onChange={(e) => {
                  const val = e.target.value;
                  setSearch(val);
                  if (val.trim().length > 0 && !ledgerOpen) {
                    setLedgerOpen(true);
                  }
                }}
              />

              {isLedgerExpanded && (
                <button
                  type="button"
                  className="icon-btn"
                  style={{ width: 26, height: 26 }}
                  title={allCollapsed ? "展开全部分组" : "折叠全部分组"}
                  aria-label={allCollapsed ? "展开全部分组" : "折叠全部分组"}
                  onClick={toggleAllCollapse}
                >
                  {allCollapsed ? (
                    <ChevronsUpDown size={13} />
                  ) : (
                    <ChevronsDownUp size={13} />
                  )}
                </button>
              )}

              {schema.concept_notes && schema.concept_notes.length > 0 && (
                <button
                  type="button"
                  className="icon-btn"
                  style={{ width: 26, height: 26 }}
                  title="查看统计口径词典与颜色说明（白色=实测真值，琥珀色=含参考基准）"
                  aria-label="统计口径说明"
                  onClick={() => setNotesOpen(true)}
                >
                  <HelpCircle size={13.5} />
                </button>
              )}

              <button
                type="button"
                className="btn btn-xs btn-ghost tcer-num"
                onClick={() => {
                  if (isLedgerExpanded) {
                    setSearch("");
                    setLedgerOpen(false);
                  } else {
                    setLedgerOpen(true);
                  }
                }}
              >
                {isLedgerExpanded ? "收起字典" : "展开字典"}
              </button>
            </div>
          </div>

          {isLedgerExpanded && (
            <div className="forensic-ledger-body">
              <div className="forensic-ledger-subbar">
                {groupTabsEl}
                <span style={{ fontSize: 11, color: "var(--fg-muted)" }}>
                  <span style={{ color: "var(--metric-basic)", marginRight: 4 }}>●</span>
                  实测真值
                  <span style={{ color: "var(--metric-compound)", margin: "0 4px 0 12px" }}>●</span>
                  参考基准
                </span>
              </div>
              {ledgerBodyEl}
            </div>
          )}
        </>
      ) : (
        <>
          <div className="metric-matrix-toolbar">
            {groupTabsEl}
            <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
              <div
                className="pill-strip"
                title="简要模式默认隐藏未触发或不适用的空项；全部模式展示完整 89 项指标槽位"
              >
                <button
                  type="button"
                  className={`pill-btn ${hideEmpty ? "active" : ""}`}
                  onClick={() => setHideEmpty(true)}
                >
                  简要
                </button>
                <button
                  type="button"
                  className={`pill-btn ${!hideEmpty ? "active" : ""}`}
                  onClick={() => setHideEmpty(false)}
                >
                  全部
                </button>
              </div>

              <input
                type="search"
                className="input"
                placeholder="搜指标…"
                title="按指标名或口径关键词筛选"
                style={{ width: 136, padding: "4px 8px", fontSize: 12 }}
                value={search}
                onChange={(e) => setSearch(e.target.value)}
              />

              <button
                type="button"
                className="icon-btn"
                title={allCollapsed ? "展开全部分组" : "折叠全部分组"}
                aria-label={allCollapsed ? "展开全部分组" : "折叠全部分组"}
                onClick={toggleAllCollapse}
              >
                {allCollapsed ? (
                  <ChevronsUpDown size={14} />
                ) : (
                  <ChevronsDownUp size={14} />
                )}
              </button>

              {schema.concept_notes && schema.concept_notes.length > 0 && (
                <button
                  type="button"
                  className="icon-btn"
                  title="查看统计口径词典与颜色说明（白色=实测真值，琥珀色=含参考基准）"
                  aria-label="统计口径说明"
                  onClick={() => setNotesOpen(true)}
                >
                  <HelpCircle size={14} />
                </button>
              )}
            </div>
          </div>
          {ledgerBodyEl}
        </>
      )}

      {/* Viewport-Clamped Floating Hover Tooltip (Zero Layout Reflow) */}
      {hovered && (
        <div
          className="metric-floating-tooltip"
          style={{
            width: tipWidth,
            left: clampedLeft,
            top: showBelow ? hovered.y + 62 : hovered.y - 8,
            transform: showBelow ? "none" : "translateY(-100%)",
          }}
        >
          <div className="metric-tooltip-head">
            <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
              <strong style={{ color: "var(--fg-white)", fontSize: 12.5 }}>
                {hovered.metric.name}
              </strong>
              {hovered.metric.unit && (
                <span style={{ color: "var(--fg-muted)", fontSize: 11 }}>
                  ({cleanMiddleDots(hovered.metric.unit)})
                </span>
              )}
              {hovered.subgroupName && (
                <span style={{ color: "var(--fg-muted)", fontSize: 10.5 }}>
                  [{cleanMiddleDots(hovered.subgroupName)}]
                </span>
              )}
            </div>
            <Badge
              tone={hovered.metric.level === "compound" ? "warn" : "native"}
            >
              {hovered.metric.level === "compound" ? "参考基准" : "实测真值"}
            </Badge>
          </div>
          <div className="metric-tooltip-body">
            {cleanMiddleDots(hovered.metric.tip)}
          </div>
        </div>
      )}

      {/* On-Demand Concept Dictionary Modal */}
      <Modal
        open={notesOpen}
        large
        title="统计口径与颜色语义说明"
        onClose={() => setNotesOpen(false)}
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 18,
            padding: "8px 12px",
            marginBottom: 14,
            borderRadius: 7,
            background: "var(--bg-1)",
            fontSize: 12,
          }}
        >
          <span>
            <span style={{ color: "var(--metric-basic)", marginRight: 6 }}>●</span>
            白色数值：本地原始日志回放实测真值
          </span>
          <span>
            <span style={{ color: "var(--metric-compound)", marginRight: 6 }}>●</span>
            琥珀色数值：含行业基准或参考系数，供横向对照
          </span>
        </div>
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(280px, 1fr))",
            gap: 10,
          }}
        >
          {schema.concept_notes.map((n) => (
            <div
              key={n.name}
              style={{
                padding: "10px 12px",
                borderRadius: 7,
                background: "var(--bg-tile)",
              }}
            >
              <div
                style={{
                  fontWeight: 600,
                  fontSize: 12.5,
                  marginBottom: 4,
                  color:
                    n.level === "compound"
                      ? "var(--metric-compound)"
                      : "var(--fg-primary)",
                }}
              >
                {cleanMiddleDots(n.name)}
              </div>
              <div
                style={{
                  fontSize: 12,
                  color: "var(--fg-secondary)",
                  lineHeight: 1.55,
                }}
              >
                {cleanMiddleDots(n.explanation)}
              </div>
            </div>
          ))}
        </div>
      </Modal>
    </div>
  );
}

/**
 * 2D Cost-vs-Output Efficiency Frontier SVG Scatter for Multi-Model Tradeoff Analysis.
 * Includes multi-pass label collision repulsion + bottom analytical frontier summary strip (zero dead void).
 */
function ModelEfficiencyFrontierChart({
  models,
  totalCost,
  effPerMtOverall,
  onSelectModel,
}: {
  models: ModelRowDto[];
  totalCost: number;
  effPerMtOverall: number | null;
  onSelectModel?: (modelId: string) => void;
}) {
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);

  const frontier = useMemo(() => {
    const useCpd = models.some(
      (r) =>
        r.comparison.code_per_dollar !== null &&
        Number.isFinite(r.comparison.code_per_dollar) &&
        (r.comparison.code_per_dollar ?? 0) > 0,
    );

    const pts = models
      .map((r) => {
        const mc = r.comparison;
        const totTok =
          mc.input_tokens +
          mc.output_tokens +
          mc.cache_creation_tokens +
          mc.cache_read_tokens;
        const effPerMt =
          r.effective_cost_per_mt ??
          (totTok > 0 ? mc.cost / (totTok / 1_000_000) : 0);
        const yVal = useCpd
          ? mc.code_per_dollar
          : mc.cache_hit_ratio !== null
            ? mc.cache_hit_ratio * 100
            : null;
        if (yVal === null || !Number.isFinite(yVal) || !Number.isFinite(effPerMt)) {
          return null;
        }
        return {
          id: mc.model_id,
          name: shortenModelId(mc.model_id) || mc.display_name,
          fullName: mc.display_name || shortenModelId(mc.model_id),
          x: Math.max(0, effPerMt),
          y: Math.max(0, yVal),
          cost: mc.cost,
          costShare: mc.cost_share,
          tokShare: mc.token_share,
          chr: mc.cache_hit_ratio !== null ? mc.cache_hit_ratio * 100 : null,
          sessions: mc.session_count,
          soloSessions: mc.solo_session_count,
        };
      })
      .filter((x): x is NonNullable<typeof x> => x !== null);

    return { useCpd, pts };
  }, [models]);

  if (frontier.pts.length < 2) return null;

  const { useCpd, pts } = frontier;
  const xs = pts.map((p) => p.x);
  const ys = pts.map((p) => p.y);
  const minX = Math.min(...xs);
  const maxX = Math.max(...xs);
  const spanX = Math.max(0.05, maxX - minX);
  const loX = Math.max(0, minX - spanX * 0.22);
  const hiX = maxX + spanX * 0.28;

  const minY = Math.min(...ys);
  const maxY = Math.max(...ys);
  const spanY = Math.max(1, maxY - minY);
  const loY = Math.max(0, minY - spanY * 0.22);
  const hiY = maxY + spanY * 0.26;

  const sortedX = [...xs].sort((a, b) => a - b);
  const sortedY = [...ys].sort((a, b) => a - b);
  const medX = sortedX[Math.floor(sortedX.length / 2)];
  const medY = sortedY[Math.floor(sortedY.length / 2)];

  const W = 440;
  const H = 252;
  const padL = 48;
  const padR = 20;
  const padT = 18;
  const padB = 32;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;

  const xAt = (v: number) => padL + ((v - loX) / Math.max(1e-6, hiX - loX)) * plotW;
  const yAt = (v: number) =>
    padT + plotH - ((v - loY) / Math.max(1e-6, hiY - loY)) * plotH;

  const PALETTE = ["#3b82f6", "#f59e0b", "#10b981", "#22d3ee", "#eab308", "#f97316"];

  const placed = pts.map((p, i) => {
    const cx = xAt(p.x);
    const cy = yAt(p.y);
    const r = Math.max(5.5, Math.min(14, 5 + Math.sqrt(Math.max(1, p.tokShare)) * 0.9));
    const estW = Math.max(38, p.name.length * 6.5 + 8);
    const anchorLeft = cx + r + estW > W - 10 || cx > padL + plotW * 0.68;
    return {
      cx,
      cy,
      r,
      estW,
      anchorLeft,
      labelY: cy + 3.5,
      color: PALETTE[i % PALETTE.length],
    };
  });

  // Multi-pass bounding-box anti-collision relaxation so close models (e.g. GPT-5.2 Codex & Sonnet 4.6) never overlap
  const labelBox = (item: (typeof placed)[number]) => {
    const x1 = item.anchorLeft
      ? item.cx - item.r - 6 - item.estW
      : item.cx + item.r + 6;
    return {
      x1,
      x2: x1 + item.estW,
      y1: item.labelY - 11,
      y2: item.labelY + 3,
    };
  };

  for (let pass = 0; pass < 6; pass++) {
    // 1. Label-vs-Label repulsion
    for (let i = 0; i < placed.length; i++) {
      for (let j = i + 1; j < placed.length; j++) {
        const bi = labelBox(placed[i]);
        const bj = labelBox(placed[j]);
        const overlapX = Math.min(bi.x2, bj.x2) - Math.max(bi.x1, bj.x1);
        const overlapY = Math.min(bi.y2, bj.y2) - Math.max(bi.y1, bj.y1);
        if (overlapX > -4 && overlapY > -3) {
          if (
            pass === 0 &&
            placed[i].anchorLeft === placed[j].anchorLeft &&
            !placed[i].anchorLeft &&
            placed[i].cx - placed[i].r - 8 - placed[i].estW > padL + 4
          ) {
            placed[i].anchorLeft = true;
            continue;
          }
          const push = (overlapY + 5) / 2;
          if (placed[i].cy <= placed[j].cy) {
            placed[i].labelY -= push;
            placed[j].labelY += push;
          } else {
            placed[i].labelY += push;
            placed[j].labelY -= push;
          }
          placed[i].labelY = Math.max(
            padT + 11,
            Math.min(padT + plotH - 5, placed[i].labelY),
          );
          placed[j].labelY = Math.max(
            padT + 11,
            Math.min(padT + plotH - 5, placed[j].labelY),
          );
        }
      }
    }
    // 2. Label-vs-Neighbor-Bubble-Circle repulsion so no label touches an overlapping bubble's perimeter
    for (let i = 0; i < placed.length; i++) {
      for (let k = 0; k < placed.length; k++) {
        if (i === k) continue;
        const bi = labelBox(placed[i]);
        const ck = placed[k];
        const padR = ck.r + 3;
        const overlapX = Math.min(bi.x2, ck.cx + padR) - Math.max(bi.x1, ck.cx - padR);
        const overlapY = Math.min(bi.y2, ck.cy + padR) - Math.max(bi.y1, ck.cy - padR);
        if (overlapX > 0 && overlapY > 0) {
          const dir = placed[i].labelY >= ck.cy ? 1 : -1;
          placed[i].labelY = Math.max(
            padT + 11,
            Math.min(padT + plotH - 5, placed[i].labelY + dir * (overlapY + 3)),
          );
        }
      }
    }
  }

  const bestRoiPt = [...pts].sort((a, b) => b.y - a.y || a.x - b.x)[0];
  const topBudgetRow = [...models].sort(
    (a, b) => b.comparison.cost - a.comparison.cost,
  )[0];
  const soloCountTotal = models.filter((m) => !m.comparison.mixed_only).length;

  const hov = hoverIdx !== null ? pts[hoverIdx] : null;
  const hovLeftPct = hoverIdx !== null ? (placed[hoverIdx].cx / W) * 100 : 50;

  return (
    <div
      className="card"
      style={{
        display: "flex",
        flexDirection: "column",
      }}
    >
      <div className="card-header" style={{ marginBottom: 6 }}>
        <h3 className="card-title">成本 vs 产出效率前沿</h3>
        <span style={{ fontSize: 11, color: "var(--fg-muted)" }}>
          {onSelectModel ? "点击气泡筛选对应会话" : "气泡大小 = Token 份额"}
        </span>
      </div>

      <div
        style={{
          position: "relative",
          flex: 1,
          display: "flex",
          flexDirection: "column",
          justifyContent: "center",
          minHeight: 244,
        }}
      >
        <svg
          viewBox={`0 0 ${W} ${H}`}
          style={{ width: "100%", height: "auto", maxHeight: 272, display: "block" }}
        >
          <rect
            x={padL}
            y={padT}
            width={plotW}
            height={plotH}
            rx={6}
            fill="rgba(10, 12, 16, 0.48)"
            stroke="rgba(255,255,255,0.065)"
          />

          {/* Top-left Sweet-Spot Frontier Quadrant Tint */}
          <rect
            x={padL}
            y={padT}
            width={Math.max(0, xAt(medX) - padL)}
            height={Math.max(0, yAt(medY) - padT)}
            fill="rgba(34, 197, 94, 0.055)"
          />

          {/* P50 Quadrant Crosshairs */}
          <line
            x1={xAt(medX)}
            x2={xAt(medX)}
            y1={padT}
            y2={padT + plotH}
            stroke="rgba(148, 163, 184, 0.24)"
            strokeDasharray="3 3"
          />
          <line
            x1={padL}
            x2={padL + plotW}
            y1={yAt(medY)}
            y2={yAt(medY)}
            stroke="rgba(148, 163, 184, 0.24)"
            strokeDasharray="3 3"
          />

          <text x={padL + 7} y={padT + 14} fill="#6ee7b7" fontSize={9.5} opacity={0.88}>
            高效低耗区
          </text>
          <text
            x={padL + plotW - 7}
            y={padT + plotH - 7}
            textAnchor="end"
            fill="#9aa3b2"
            fontSize={9}
            opacity={0.55}
          >
            重度旗舰区
          </text>

          {[0, 0.5, 1].map((f) => {
            const gy = padT + plotH * (1 - f);
            const gx = padL + plotW * f;
            const vy = loY + (hiY - loY) * f;
            const vx = loX + (hiX - loX) * f;
            return (
              <g key={f}>
                <text
                  x={padL - 6}
                  y={gy + 3.5}
                  textAnchor="end"
                  fill="#687282"
                  fontSize={9.5}
                  style={{ fontVariantNumeric: "tabular-nums" }}
                >
                  {useCpd ? fmtCompactCount(vy) : `${vy.toFixed(0)}%`}
                </text>
                <text
                  x={gx}
                  y={padT + plotH + 14}
                  textAnchor={f === 0 ? "start" : f === 1 ? "end" : "middle"}
                  fill="#687282"
                  fontSize={9.5}
                  style={{ fontVariantNumeric: "tabular-nums" }}
                >
                  ${vx.toFixed(2)}
                </text>
              </g>
            );
          })}

          <text
            x={padL + plotW / 2}
            y={H - 3}
            textAnchor="middle"
            fill="#8b95a5"
            fontSize={10}
          >
            百万 Token 有效单价 ($/MT)
          </text>
          <text
            x={12}
            y={padT + plotH / 2}
            textAnchor="middle"
            fill="#8b95a5"
            fontSize={10}
            transform={`rotate(-90 12 ${padT + plotH / 2})`}
          >
            {useCpd ? "每美元产出 (行/$)" : "缓存命中率 (%)"}
          </text>

          {pts.map((p, idx) => {
            const { cx, cy, r, anchorLeft, labelY, color } = placed[idx];
            const isHov = hoverIdx === idx;
            const lx = anchorLeft ? cx - r - 6 : cx + r + 6;
            const needsLeader = Math.abs(labelY - (cy + 3.5)) > 7;
            return (
              <g
                key={p.id}
                style={{ cursor: "pointer" }}
                onMouseEnter={() => setHoverIdx(idx)}
                onMouseLeave={() => setHoverIdx(null)}
                onClick={() => onSelectModel?.(p.id)}
              >
                {needsLeader && (
                  <line
                    x1={anchorLeft ? cx - r - 1 : cx + r + 1}
                    y1={cy}
                    x2={anchorLeft ? lx + 2 : lx - 2}
                    y2={labelY - 3}
                    stroke="rgba(255,255,255,0.28)"
                    strokeWidth={0.9}
                    strokeDasharray="2 2"
                  />
                )}
                <circle
                  cx={cx}
                  cy={cy}
                  r={isHov ? r + 2.4 : r}
                  fill={color}
                  fillOpacity={isHov ? 0.94 : 0.74}
                  stroke={isHov ? "#ffffff" : "rgba(255,255,255,0.58)"}
                  strokeWidth={isHov ? 1.8 : 1.1}
                />
                <text
                  x={lx}
                  y={labelY}
                  textAnchor={anchorLeft ? "end" : "start"}
                  fill={isHov ? "#ffffff" : "#edf0f5"}
                  fontSize={10.5}
                  fontWeight={600}
                >
                  {p.name}
                </text>
              </g>
            );
          })}
        </svg>

        {hov && (
          <div
            className="chart-floating-hud tcer-num"
            style={{
              left: hovLeftPct > 55 ? undefined : `${Math.max(6, hovLeftPct + 2)}%`,
              right: hovLeftPct > 55 ? `${Math.max(6, 100 - hovLeftPct + 2)}%` : undefined,
            }}
          >
            <div className="chart-hud-title">{hov.fullName}</div>
            <div className="chart-hud-row">
              <span>有效单价</span>
              <strong className="metric-val-cost">${hov.x.toFixed(2)}/MT</strong>
            </div>
            <div className="chart-hud-row">
              <span>{useCpd ? "每美元产出" : "缓存命中率"}</span>
              <strong>
                {useCpd ? `${fmtCompactCount(hov.y)} 行/$` : `${hov.y.toFixed(1)}%`}
              </strong>
            </div>
            <div className="chart-hud-sub">
              成本 {fmtModelUsd(hov.cost)} ({hov.costShare.toFixed(1)}%) / {hov.sessions} 会话
            </div>
          </div>
        )}
      </div>

      {/* Bottom Analytical Frontier Insight Footer (Zero Dead Space) */}
      <div className="frontier-summary-strip tcer-num">
        <div
          className="frontier-summary-cell"
          title={
            bestRoiPt
              ? `${bestRoiPt.fullName}：有效单价 $${bestRoiPt.x.toFixed(2)}/MT`
              : undefined
          }
        >
          <span className="frontier-summary-label">
            {useCpd ? "最高产出性价比" : "最高缓存复用"}
          </span>
          <span className="frontier-summary-val">
            {bestRoiPt && <VendorIcon model={bestRoiPt.id} size={12} />}
            <span>{bestRoiPt ? bestRoiPt.name : "-"}</span>
          </span>
          <span className="frontier-summary-sub" style={{ color: "#6ee7b7" }}>
            {bestRoiPt
              ? useCpd
                ? `${fmtCompactCount(bestRoiPt.y)} 行/$`
                : `命中 ${bestRoiPt.y.toFixed(1)}%`
              : "-"}
          </span>
        </div>

        <div
          className="frontier-summary-cell"
          title={
            topBudgetRow
              ? `${topBudgetRow.comparison.display_name}：累计 ${fmtModelUsd(topBudgetRow.comparison.cost)}`
              : undefined
          }
        >
          <span className="frontier-summary-label">主力预算负载</span>
          <span className="frontier-summary-val">
            {topBudgetRow && (
              <VendorIcon model={topBudgetRow.comparison.model_id} size={12} />
            )}
            <span>
              {topBudgetRow
                ? shortenModelId(topBudgetRow.comparison.model_id) ||
                  topBudgetRow.comparison.display_name
                : "-"}
            </span>
          </span>
          <span className="frontier-summary-sub metric-val-cost">
            {topBudgetRow
              ? `${fmtModelUsd(topBudgetRow.comparison.cost)} (${topBudgetRow.comparison.cost_share.toFixed(0)}%)`
              : "-"}
          </span>
        </div>

        <div
          className="frontier-summary-cell"
          title={`全工作区 ${models.length} 个计费模型加权有效单价（独立评估 ${soloCountTotal} 个）`}
        >
          <span className="frontier-summary-label">全盘加权单价</span>
          <span className="frontier-summary-val">
            {effPerMtOverall !== null ? `$${effPerMtOverall.toFixed(2)}/MT` : "-"}
          </span>
          <span className="frontier-summary-sub">
            总计 {fmtModelUsd(totalCost)} / {models.length} 模型
          </span>
        </div>
      </div>
    </div>
  );
}

export function ModelComparisonGrid({
  schema,
  models,
  modelSwitchStats,
  modelTransitions,
  crossSourceModels,
  activeSessionModels,
  onSelectModel,
}: {
  schema: MetricSchemaBundle;
  models: ModelRowDto[];
  modelSwitchStats?: ModelSwitchStats | null;
  modelTransitions?: ModelTransitionDto[];
  crossSourceModels?: CrossSourceModelRow[];
  activeSessionModels?: string[];
  onSelectModel?: (modelId: string) => void;
}) {
  const [shareMode, setShareMode] = useState<"cost" | "tokens">("cost");

  if (models.length === 0) {
    return (
      <div className="card" style={{ color: "var(--fg-secondary)" }}>
        当前范围暂无模型计费记录
      </div>
    );
  }

  const anyMixedOnly = models.some((m) => m.comparison.mixed_only);
  const multiModel = models.length >= 2;
  const activeSet = useMemo(
    () => new Set(activeSessionModels || []),
    [activeSessionModels],
  );

  // Summary KPIs & overall aggregate token/cache composition across models
  const summary = useMemo(() => {
    let totalCost = 0;
    let totalTok = 0;
    let totalCr = 0;
    let totalCw = 0;
    let totalIn = 0;
    let totalOut = 0;
    let totalSavings = 0;
    let hasSavings = false;
    for (const r of models) {
      const mc = r.comparison;
      totalCost += mc.cost;
      totalCr += mc.cache_read_tokens;
      totalCw += mc.cache_creation_tokens;
      totalIn += mc.input_tokens;
      totalOut += mc.output_tokens;
      totalTok +=
        mc.input_tokens +
        mc.output_tokens +
        mc.cache_creation_tokens +
        mc.cache_read_tokens;
      if (typeof r.cache_net_savings_usd === "number") {
        totalSavings += r.cache_net_savings_usd;
        hasSavings = true;
      }
    }
    return {
      totalCost,
      totalTok,
      totalCr,
      totalCw,
      totalIn,
      totalOut,
      crPct: totalTok > 0 ? (totalCr / totalTok) * 100 : 0,
      cwPct: totalTok > 0 ? (totalCw / totalTok) * 100 : 0,
      inPct: totalTok > 0 ? (totalIn / totalTok) * 100 : 0,
      outPct: totalTok > 0 ? (totalOut / totalTok) * 100 : 0,
      totalSavings,
      hasSavings,
      effPerMt: totalTok > 0 ? totalCost / (totalTok / 1_000_000) : null,
    };
  }, [models]);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      {/* Top Bento Row: Decluttered Share & Overall Composition + 2D Cost-Output Efficiency Frontier */}
      <div
        className={multiModel ? "obs-bento-row obs-bento-primary" : undefined}
      >
        <div className="card">
          <div className="card-header">
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <h3 className="card-title">
                {multiModel ? "模型份额与缓存经济" : "模型 Token 与缓存经济构成"}
              </h3>
              {anyMixedOnly && (
                <Badge
                  tone="warn"
                  title="Token、成本与缓存按逐消息 per_model 精确统计；代码效率与行为指标仅统计单模型独立会话，仅在混合会话出现的模型标为「不适用」"
                >
                  含混用会话
                </Badge>
              )}
              {summary.hasSavings && Math.abs(summary.totalSavings) >= 0.001 && (
                <Badge
                  tone={summary.totalSavings >= 0 ? "success" : "danger"}
                  title="相对无缓存全价输入的净节省金额"
                >
                  {summary.totalSavings >= 0
                    ? `缓存净省 ${fmtModelUsd(summary.totalSavings)}`
                    : `缓存写溢价 +${fmtModelUsd(Math.abs(summary.totalSavings))}`}
                </Badge>
              )}
            </div>

            {multiModel && (
              <div className="pill-strip" role="tablist" aria-label="份额维度切换">
                <button
                  type="button"
                  role="tab"
                  aria-selected={shareMode === "cost"}
                  className={`pill-btn ${shareMode === "cost" ? "active" : ""}`}
                  onClick={() => setShareMode("cost")}
                >
                  按成本
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={shareMode === "tokens"}
                  className={`pill-btn ${shareMode === "tokens" ? "active" : ""}`}
                  onClick={() => setShareMode("tokens")}
                >
                  按 Token
                </button>
              </div>
            )}
          </div>

          {/* Single overall composition bar replacing per-row stacked 3-bar noise */}
          {summary.totalTok > 0 && (
            <div
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 6,
                marginBottom: 14,
                paddingBottom: 12,
                borderBottom: "1px solid var(--border-subtle)",
              }}
            >
              <div
                className="token-comp-bar"
                style={{ height: 4 }}
                title={`总 Token 构成：缓存读 ${summary.crPct.toFixed(1)}% / 缓存写 ${summary.cwPct.toFixed(1)}% / 输入 ${summary.inPct.toFixed(1)}% / 输出 ${summary.outPct.toFixed(1)}%`}
              >
                {summary.crPct > 0 && (
                  <div style={{ width: `${summary.crPct}%`, background: "#10b981" }} />
                )}
                {summary.cwPct > 0 && (
                  <div style={{ width: `${summary.cwPct}%`, background: "#f59e0b" }} />
                )}
                {summary.inPct > 0 && (
                  <div style={{ width: `${summary.inPct}%`, background: "#3b82f6" }} />
                )}
                {summary.outPct > 0 && (
                  <div style={{ width: `${summary.outPct}%`, background: "#38bdf8" }} />
                )}
              </div>
              <div
                className="chart-legend-inline tcer-num"
                style={{ fontSize: "var(--text-2xs)", justifyContent: "space-between", flexWrap: "wrap", gap: 8 }}
              >
                <div style={{ display: "inline-flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
                  <span className="chart-legend-item">
                    <span className="chart-legend-dot" style={{ background: "#10b981" }} />
                    缓存读 {summary.crPct.toFixed(0)}%
                  </span>
                  <span className="chart-legend-item">
                    <span className="chart-legend-dot" style={{ background: "#f59e0b" }} />
                    缓存写 {summary.cwPct.toFixed(0)}%
                  </span>
                  <span className="chart-legend-item">
                    <span className="chart-legend-dot" style={{ background: "#3b82f6" }} />
                    输入 {summary.inPct.toFixed(0)}%
                  </span>
                  <span className="chart-legend-item">
                    <span className="chart-legend-dot" style={{ background: "#38bdf8" }} />
                    输出 {summary.outPct.toFixed(0)}%
                  </span>
                </div>
                <span style={{ color: "var(--fg-muted)" }}>
                  总计 {fmtCompactCount(summary.totalTok)} tok
                </span>
              </div>
            </div>
          )}

          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            {models.map((row) => {
              const mc = row.comparison;
              const costPct = Math.max(0, Math.min(100, mc.cost_share));
              const tokPct = Math.max(0, Math.min(100, mc.token_share));
              const totTok =
                mc.input_tokens +
                mc.output_tokens +
                mc.cache_creation_tokens +
                mc.cache_read_tokens;
              const effPerMt =
                row.effective_cost_per_mt ??
                (totTok > 0 ? mc.cost / (totTok / 1_000_000) : null);
              const isActiveSess = activeSet.has(mc.model_id);
              const activeSharePct = shareMode === "cost" ? costPct : tokPct;
              const activeShareColor = shareMode === "cost" ? "#f59e0b" : "#3b82f6";

              return (
                <div
                  key={mc.model_id}
                  className={`model-econ-row ${isActiveSess ? "is-active-session" : ""}`}
                  style={onSelectModel ? { cursor: "pointer" } : undefined}
                  onClick={() => onSelectModel?.(mc.model_id)}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    const summaryLine = `${mc.display_name || mc.model_id} (${mc.model_id}) — ${mc.session_count} 会话 / 成本 ${fmtModelUsd(mc.cost)} / Token ${fmtCompactCount(totTok)}${effPerMt !== null ? ` / 等效单价 $${effPerMt.toFixed(2)}/MT` : ""}`;
                    openContextMenu(
                      e.clientX,
                      e.clientY,
                      [
                        ...(onSelectModel
                          ? [
                              {
                                id: "filter-model",
                                label: "在概览工作台筛选该模型会话",
                                tone: "accent" as const,
                                onSelect: () => onSelectModel(mc.model_id),
                              },
                              { kind: "divider" as const, id: "div-m1" },
                            ]
                          : []),
                        {
                          id: "copy-model-id",
                          label: `复制模型标识 (${mc.model_id})`,
                          onSelect: () =>
                            copyToClipboardToast(
                              mc.model_id,
                              `已复制模型标识 ${mc.model_id}`,
                            ),
                        },
                        {
                          id: "copy-model-summary",
                          label: "复制模型经济学摘要",
                          onSelect: () =>
                            copyToClipboardToast(
                              summaryLine,
                              "已复制模型经济学摘要",
                            ),
                        },
                      ],
                      mc.display_name || shortenModelId(mc.model_id),
                    );
                  }}
                  title={[
                    `${mc.display_name} (${mc.model_id})`,
                    `参与 ${mc.session_count} 会话（独立 ${mc.solo_session_count}${row.turn_count ? ` / ${row.turn_count} 回合` : ""}）`,
                    `Token 构成：缓存读 ${fmtCompactCount(mc.cache_read_tokens)} / 缓存写 ${fmtCompactCount(mc.cache_creation_tokens)} / 输入 ${fmtCompactCount(mc.input_tokens)} / 输出 ${fmtCompactCount(mc.output_tokens)}`,
                    row.pricing_note ? `计价说明：${cleanMiddleDots(row.pricing_note)}` : "",
                    onSelectModel ? "点击在概览工作台中筛选该模型参与的会话" : "",
                  ]
                    .filter(Boolean)
                    .join("\n")}
                >
                  <div style={{ display: "flex", alignItems: "center", gap: 9, minWidth: 0 }}>
                    <VendorIcon model={mc.model_id} size={17} showFallback />
                    <div style={{ minWidth: 0 }}>
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 6,
                        }}
                      >
                        <span
                          style={{
                            fontWeight: 600,
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {mc.display_name || shortenModelId(mc.model_id)}
                        </span>
                        {isActiveSess && (
                          <Badge tone="native">当前会话</Badge>
                        )}
                        {row.is_default_fallback && (
                          <Badge tone="warn" title="未命中精确价表，按默认兜底单价估算">
                            默认单价
                          </Badge>
                        )}
                      </div>
                      <div
                        className="tcer-num"
                        style={{
                          fontSize: 11,
                          color: "var(--fg-muted)",
                          display: "flex",
                          alignItems: "center",
                          gap: 6,
                          flexWrap: "wrap",
                        }}
                      >
                        <span>
                          {mc.session_count} 会话
                          {mc.mixed_only
                            ? " / 混用"
                            : ` / 独立 ${mc.solo_session_count}`}
                        </span>
                        {effPerMt !== null && <span>${effPerMt.toFixed(2)}/MT</span>}
                      </div>
                    </div>
                  </div>

                  {/* Single clean 3px share bar */}
                  <div
                    className="share-bar-track"
                    style={{ height: 3 }}
                    title={
                      multiModel
                        ? shareMode === "cost"
                          ? `成本份额 ${costPct.toFixed(1)}%（${fmtModelUsd(mc.cost)}）`
                          : `Token 份额 ${tokPct.toFixed(1)}%（${fmtCompactCount(totTok)}）`
                        : `总计 ${fmtCompactCount(totTok)} tok`
                    }
                  >
                    <div
                      className="share-bar-fill"
                      style={{
                        width: `${
                          multiModel
                            ? Math.max(activeSharePct > 0 ? 2 : 0, activeSharePct)
                            : 100
                        }%`,
                        background: multiModel ? activeShareColor : "#3b82f6",
                      }}
                    />
                  </div>

                  <div className="tcer-num" style={{ textAlign: "right", fontSize: 12 }}>
                    <div className="metric-val-cost" style={{ fontWeight: 650 }}>
                      {shareMode === "cost" || !multiModel ? (
                        <>
                          {fmtModelUsd(mc.cost)}
                          {multiModel && (
                            <span style={{ color: "var(--fg-muted)", fontWeight: 500, marginLeft: 5 }}>
                              {costPct.toFixed(1)}%
                            </span>
                          )}
                        </>
                      ) : (
                        <>
                          <span style={{ color: "var(--fg-primary)" }}>
                            {fmtCompactCount(totTok)}
                          </span>
                          <span style={{ color: "var(--fg-muted)", fontWeight: 500, marginLeft: 5 }}>
                            {tokPct.toFixed(1)}%
                          </span>
                        </>
                      )}
                    </div>
                    <div
                      style={{
                        color: "var(--fg-muted)",
                        fontSize: 11,
                        display: "flex",
                        justifyContent: "flex-end",
                        gap: 7,
                      }}
                    >
                      <span>
                        {shareMode === "cost" || !multiModel
                          ? `${fmtCompactCount(totTok)} tok`
                          : fmtModelUsd(mc.cost)}
                      </span>
                      {typeof row.cache_net_savings_usd === "number" &&
                      Math.abs(row.cache_net_savings_usd) >= 0.001 ? (
                        <span
                          style={{
                            color:
                              row.cache_net_savings_usd >= 0
                                ? "#6ee7b7"
                                : "#fca5a5",
                          }}
                        >
                          {row.cache_net_savings_usd >= 0
                            ? `省 ${fmtModelUsd(row.cache_net_savings_usd)}`
                            : `+${fmtModelUsd(Math.abs(row.cache_net_savings_usd))}`}
                        </span>
                      ) : (
                        mc.cache_hit_ratio !== null && (
                          <span style={{ color: "#6ee7b7" }}>
                            命中 {(mc.cache_hit_ratio * 100).toFixed(0)}%
                          </span>
                        )
                      )}
                    </div>
                  </div>
                </div>
              );
            })}
          </div>
        </div>

        {multiModel && (
          <ModelEfficiencyFrontierChart
            models={models}
            totalCost={summary.totalCost}
            effPerMtOverall={summary.effPerMt}
            onSelectModel={onSelectModel}
          />
        )}
      </div>

      {/* Optional Model Routing & Switch Dynamics Strip */}
      {((modelSwitchStats && modelSwitchStats.switch_count > 0) ||
        (modelTransitions && modelTransitions.length > 0)) && (
        <div className="card">
          <div className="card-header" style={{ marginBottom: 8 }}>
            <h3 className="card-title">会话内模型切换与路由分布</h3>
            {modelSwitchStats && (
              <div className="chart-legend-inline tcer-num">
                <span>单模型会话 {modelSwitchStats.single_model_sessions}</span>
                <span>混用会话 {modelSwitchStats.switch_sessions}</span>
                <span>切换 {modelSwitchStats.switch_count} 次</span>
                {modelSwitchStats.delegations > 0 && (
                  <Badge tone="success">下放轻量 {modelSwitchStats.delegations}</Badge>
                )}
                {modelSwitchStats.escalations > 0 && (
                  <Badge tone="warn">升级旗舰 {modelSwitchStats.escalations}</Badge>
                )}
              </div>
            )}
          </div>
          {modelTransitions && modelTransitions.length > 0 && (
            <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
              {modelTransitions.slice(0, 8).map((tr, idx) => (
                <div
                  key={`${tr.from_model}-${tr.to_model}-${idx}`}
                  className="hotspot-chip tcer-num"
                >
                  <VendorIcon model={tr.from_model} size={13} />
                  <span>{tr.from_label || shortenModelId(tr.from_model)}</span>
                  <ArrowRight size={12} style={{ color: "var(--fg-muted)" }} />
                  <VendorIcon model={tr.to_model} size={13} />
                  <span>{tr.to_label || shortenModelId(tr.to_model)}</span>
                  <strong>×{tr.count}</strong>
                </div>
              ))}
            </div>
          )}
        </div>
      )}

      {/* Per-Group SSOT Model Matrices with VALUE_BEST Winners & Inline Proportional Bars */}
      {schema.model_groups.map((g) => {
        const cols: MetricDef[] =
          g.subgroups && g.subgroups.length > 0
            ? g.subgroups.flatMap((sg) => sg.metrics)
            : g.metrics;

        // Precompute per-column best value (VALUE_BEST)
        const colBest = new Map<string, number | null>();
        for (const m of cols) {
          const vals: number[] = [];
          for (const r of models) {
            const rv = r.raw_values[m.key];
            const dv = r.display_values[m.key];
            if (
              rv !== null &&
              rv !== undefined &&
              Number.isFinite(rv) &&
              dv !== "不适用" &&
              dv !== "-"
            ) {
              vals.push(rv);
            }
          }
          let bestVal: number | null = null;
          if (multiModel && vals.length >= 2) {
            if (m.sentiment === "up") {
              bestVal = Math.max(...vals);
            } else if (m.sentiment === "down") {
              bestVal = Math.min(...vals);
            }
          }
          colBest.set(m.key, bestVal);
        }

        return (
          <div key={g.id} className="data-table-wrap">
            <div
              style={{
                padding: "9px 14px",
                borderBottom: "1px solid var(--border-subtle)",
                fontWeight: 600,
                background: "var(--bg-2)",
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
              }}
            >
              <span>{cleanMiddleDots(g.name)}</span>
              {multiModel && cols.some((c) => colBest.get(c.key) !== null) && (
                <span
                  style={{
                    fontSize: 11,
                    fontWeight: 500,
                    color: "#D0B344",
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 4,
                  }}
                >
                  <Award size={12} />
                  金色标记为该项对比最优
                </span>
              )}
            </div>
            <table className="data-table">
              <thead>
                <tr>
                  <th style={{ minWidth: 184 }}>模型</th>
                  {cols.map((m) => (
                    <th key={m.key} className="num" title={cleanMiddleDots(m.tip)}>
                      {cleanMiddleDots(m.name)}
                      {m.unit ? ` (${cleanMiddleDots(m.unit)})` : ""}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {models.map((row) => (
                  <tr key={row.comparison.model_id}>
                    <td>
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 8,
                        }}
                        title={`${row.comparison.display_name}\n${row.comparison.model_id}`}
                      >
                        <VendorIcon
                          model={row.comparison.model_id}
                          size={15}
                          showFallback
                        />
                        <span style={{ fontWeight: 600 }}>
                          {row.comparison.display_name ||
                            shortenModelId(row.comparison.model_id)}
                        </span>
                      </div>
                    </td>
                    {cols.map((m) => {
                      const fullVal = cleanMiddleDots(row.display_values[m.key] ?? "-");
                      const raw = row.raw_values[m.key];
                      const isNa = fullVal === "不适用";
                      const isDash = fullVal === "-";
                      const compactVal = compactModelCellDisplay(
                        fullVal,
                        raw,
                        m.fmt,
                      );
                      const bestVal = colBest.get(m.key);
                      const isBest =
                        !isNa &&
                        !isDash &&
                        bestVal !== null &&
                        bestVal !== undefined &&
                        raw !== null &&
                        raw !== undefined &&
                        Math.abs(raw - bestVal) <=
                          Math.max(1e-9, Math.abs(bestVal) * 1e-6);

                      return (
                        <td
                          key={m.key}
                          className={`num ${
                            isNa
                              ? ""
                              : isBest
                                ? "model-cell-best"
                                : m.level === "compound"
                                  ? "metric-val-compound"
                                  : m.fmt === "money"
                                    ? "metric-val-cost"
                                    : "metric-val-basic"
                          }`}
                          title={
                            isBest
                              ? `${fullVal}（该指标当前对比最优）`
                              : fullVal !== compactVal
                                ? `精确值：${fullVal}`
                                : undefined
                          }
                        >
                          {isNa ? (
                            <span className="metric-val-na">不适用</span>
                          ) : (
                            <div className="model-cell-val-row">
                              {isBest && (
                                <span className="model-best-dot" aria-hidden="true" />
                              )}
                              <span>{compactVal}</span>
                            </div>
                          )}
                        </td>
                      );
                    })}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        );
      })}

      {/* Cross-Source Same-Model Comparison Matrix (when analyzing All Native Sources) */}
      {crossSourceModels && crossSourceModels.length > 0 && (
        <div className="data-table-wrap">
          <div
            style={{
              padding: "9px 14px",
              borderBottom: "1px solid var(--border-subtle)",
              fontWeight: 600,
              background: "var(--bg-2)",
            }}
          >
            同模型跨执行器效能对照
          </div>
          <table className="data-table">
            <thead>
              <tr>
                <th>模型</th>
                <th>执行器来源</th>
                <th className="num">独立会话</th>
                <th className="num">缓存命中率</th>
                <th className="num">千行代码成本</th>
                <th className="num">TCER</th>
              </tr>
            </thead>
            <tbody>
              {crossSourceModels.flatMap((cm) =>
                cm.sources.map((cell, ci) => (
                  <tr key={`${cm.model}-${cell.source}`}>
                    {ci === 0 && (
                      <td rowSpan={cm.sources.length}>
                        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                          <VendorIcon model={cm.model} size={15} showFallback />
                          <div>
                            <div style={{ fontWeight: 600 }}>
                              {cm.label || shortenModelId(cm.model)}
                            </div>
                            <div className="tcer-num" style={{ fontSize: 11, color: "var(--fg-muted)" }}>
                              {fmtCompactCount(cm.tokens)} tok
                            </div>
                          </div>
                        </div>
                      </td>
                    )}
                    <td>
                      <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                        <SourceIcon source={cell.source} size={14} />
                        <span>{formatProviderLabel(cell.source)}</span>
                      </div>
                    </td>
                    <td className="num">{cell.n}</td>
                    <td className="num">
                      {cell.chr !== null ? `${(cell.chr * 100).toFixed(1)}%` : "-"}
                    </td>
                    <td className="num metric-val-cost">
                      {cell.cpe !== null ? fmtModelUsd(cell.cpe) : "-"}
                    </td>
                    <td className="num metric-val-compound">
                      {cell.tcer !== null ? fmtCompactCount(cell.tcer) : "-"}
                    </td>
                  </tr>
                )),
              )}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

export function ConceptNotesPanel({ notes }: { notes: ConceptNote[] }) {
  const [open, setOpen] = useState(false);
  if (!notes || notes.length === 0) return null;
  return (
    <div className="metric-group-card" style={{ marginTop: 14 }}>
      <button
        type="button"
        className={`metric-group-header ${open ? "open" : ""}`}
        onClick={() => setOpen((v) => !v)}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <span
            style={{
              color: "var(--fg-muted)",
              display: "inline-flex",
              alignItems: "center",
            }}
          >
            {open ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
          </span>
          <span style={{ fontWeight: 600, fontSize: 13 }}>统计口径词典</span>
          <Badge tone="neutral">{notes.length}</Badge>
        </div>
      </button>
      {open && (
        <div
          className="metric-group-body"
          style={{
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(290px, 1fr))",
            gap: 10,
          }}
        >
          {notes.map((n) => (
            <div
              key={n.name}
              style={{
                padding: "10px 12px",
                borderRadius: 7,
                background: "var(--bg-tile)",
              }}
            >
              <div
                style={{
                  fontWeight: 600,
                  fontSize: 12.5,
                  marginBottom: 4,
                  color:
                    n.level === "compound"
                      ? "var(--metric-compound)"
                      : "var(--fg-primary)",
                }}
              >
                {cleanMiddleDots(n.name)}
              </div>
              <div
                style={{
                  fontSize: 12,
                  color: "var(--fg-secondary)",
                  lineHeight: 1.55,
                }}
              >
                {cleanMiddleDots(n.explanation)}
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

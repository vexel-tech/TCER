import React, { useMemo, useState } from "react";
import { VendorIcon } from "./BrandIcons";
import { Badge, KpiCard, Modal } from "./primitives";
import type {
  ConceptNote,
  MetricDef,
  MetricGroup,
  MetricSchemaBundle,
  ModelRowDto,
} from "./types";

interface HoveredMetricState {
  groupId: string;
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
        const val = displayValues[k] ?? "-";
        return (
          <KpiCard
            key={k}
            label={def.name}
            value={val}
            compound={def.level === "compound" || def.fmt === "money"}
            tip={`${def.tip}${def.unit ? `（单位：${def.unit}）` : ""}`}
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
}: {
  schema: MetricSchemaBundle;
  displayValues: Record<string, string>;
  onSelectMetric?: (metric: MetricDef) => void;
  defaultBrief?: boolean;
}) {
  const [activeGroup, setActiveGroup] = useState<string>("all");
  const [search, setSearch] = useState<string>("");
  const [hideEmpty, setHideEmpty] = useState<boolean>(defaultBrief);
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>({});
  const [notesOpen, setNotesOpen] = useState<boolean>(false);
  const [hovered, setHovered] = useState<HoveredMetricState | null>(null);

  const q = search.trim().toLowerCase();
  const approxSet = useMemo(() => new Set(schema.approx_keys), [schema.approx_keys]);

  const isEmptyVal = (val: string) =>
    !val || val === "-" || val === schema.unsupported_label || val === "不适用";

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
        const allInGroup =
          g.subgroups && g.subgroups.length > 0
            ? g.subgroups.flatMap((sg) => sg.metrics)
            : g.metrics;
        const activeCount = allInGroup.filter(
          (m) => !isEmptyVal(displayValues[m.key] ?? "-"),
        ).length;

        if (g.subgroups && g.subgroups.length > 0) {
          const sgs = g.subgroups
            .map((sg) => ({
              ...sg,
              metrics: sg.metrics.filter(matchMetric),
            }))
            .filter((sg) => sg.metrics.length > 0);
          return {
            ...g,
            subgroups: sgs,
            metrics: [],
            totalCount: allInGroup.length,
            activeCount,
          };
        }
        return {
          ...g,
          metrics: g.metrics.filter(matchMetric),
          subgroups: null,
          totalCount: allInGroup.length,
          activeCount,
        };
      })
      .filter(
        (g) =>
          g.metrics.length > 0 ||
          (g.subgroups !== null && g.subgroups.length > 0),
      );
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
  ) => {
    const rect = e.currentTarget.getBoundingClientRect();
    setHovered({
      groupId,
      metric: m,
      x: rect.left + rect.width / 2,
      y: rect.top,
    });
  };

  const renderMetricCell = (groupId: string, m: MetricDef) => {
    const val = displayValues[m.key] ?? "-";
    const isNa = val === schema.unsupported_label || val === "不适用";
    const isDash = val === "-";
    const isCompound = m.level === "compound";
    const isMoney = m.fmt === "money" && !isNa && !isDash;
    const isApprox = approxSet.has(m.key);

    return (
      <div
        key={m.key}
        className={`metric-cell ${isNa || isDash ? "metric-cell-dim" : ""}`}
        style={{ cursor: onSelectMetric ? "pointer" : "default" }}
        onPointerEnter={(e) => handleTileHover(e, groupId, m)}
        onPointerLeave={() =>
          setHovered((prev) => (prev?.metric.key === m.key ? null : prev))
        }
        onClick={() => onSelectMetric?.(m)}
      >
        <div className="metric-cell-top">
          <span className="metric-cell-name">
            {m.name}
            {isApprox ? " ≈" : ""}
          </span>
          {m.unit && <span className="metric-cell-unit">{m.unit}</span>}
        </div>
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
      </div>
    );
  };

  // Compute clamped floating tooltip coordinates
  const winW = typeof window !== "undefined" ? window.innerWidth : 1280;
  const tipWidth = 310;
  const clampedLeft = hovered
    ? Math.max(12, Math.min(winW - tipWidth - 12, hovered.x - tipWidth / 2))
    : 0;
  const showBelow = hovered ? hovered.y < 130 : false;

  return (
    <div className="metric-matrix-section">
      <div className="metric-matrix-toolbar">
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
              {g.name}
            </button>
          ))}
        </div>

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
            onClick={toggleAllCollapse}
          >
            {allCollapsed ? "⊞" : "⊟"}
          </button>

          {schema.concept_notes && schema.concept_notes.length > 0 && (
            <button
              type="button"
              className="icon-btn"
              title="查看统计口径词典与颜色说明（白色=实测真值，琥珀色=含参考基准）"
              onClick={() => setNotesOpen(true)}
            >
              ?
            </button>
          )}
        </div>
      </div>

      <div className="metric-groups-stack">
        {filteredGroups.map((g) => {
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
                      fontSize: 11.5,
                      width: 11,
                      display: "inline-block",
                    }}
                  >
                    {isCollapsed ? "▸" : "▾"}
                  </span>
                  <span style={{ fontWeight: 600, fontSize: 13 }}>
                    {g.name}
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
                  {g.subgroups && g.subgroups.length > 0 ? (
                    <div
                      style={{
                        display: "flex",
                        flexDirection: "column",
                        gap: 14,
                      }}
                    >
                      {g.subgroups.map((sg) => (
                        <div key={sg.name}>
                          <div className="metric-subgroup-title">{sg.name}</div>
                          <div className="metric-subgrid">
                            {sg.metrics.map((m) => renderMetricCell(g.id, m))}
                          </div>
                        </div>
                      ))}
                    </div>
                  ) : (
                    <div className="metric-subgrid">
                      {g.metrics.map((m) => renderMetricCell(g.id, m))}
                    </div>
                  )}
                </div>
              )}
            </div>
          );
        })}
      </div>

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
                  ({hovered.metric.unit})
                </span>
              )}
            </div>
            <Badge
              tone={hovered.metric.level === "compound" ? "warn" : "native"}
            >
              {hovered.metric.level === "compound" ? "参考基准" : "实测真值"}
            </Badge>
          </div>
          <div className="metric-tooltip-body">{hovered.metric.tip}</div>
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
                {n.name}
              </div>
              <div
                style={{
                  fontSize: 12,
                  color: "var(--fg-secondary)",
                  lineHeight: 1.55,
                }}
              >
                {n.explanation}
              </div>
            </div>
          ))}
        </div>
      </Modal>
    </div>
  );
}

export function ModelComparisonGrid({
  schema,
  models,
}: {
  schema: MetricSchemaBundle;
  models: ModelRowDto[];
}) {
  if (models.length === 0) {
    return (
      <div className="card" style={{ color: "var(--fg-secondary)" }}>
        当前范围暂无模型计费记录
      </div>
    );
  }

  const anyMixedOnly = models.some((m) => m.comparison.mixed_only);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      {/* Share Overview Bar */}
      <div className="card">
        <div className="card-header">
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <h3 className="card-title">模型份额分布</h3>
            {anyMixedOnly && (
              <Badge
                tone="warn"
                title="Token、成本与缓存按逐消息 per_model 精确统计；代码效率与行为指标仅统计单模型独立会话，仅在混合会话出现的模型标为「不适用」"
              >
                含混用会话
              </Badge>
            )}
          </div>
          <div className="chart-legend-inline">
            <span className="chart-legend-item">
              <span className="chart-legend-dot" style={{ background: "var(--accent-native)" }} />
              成本份额
            </span>
            <span className="chart-legend-item">
              <span className="chart-legend-dot" style={{ background: "var(--accent-orch)" }} />
              Token 份额
            </span>
          </div>
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          {models.map((row) => {
            const mc = row.comparison;
            const costPct = Math.max(0, Math.min(100, mc.cost_share));
            const tokPct = Math.max(0, Math.min(100, mc.token_share));
            return (
              <div
                key={mc.model_id}
                style={{
                  display: "grid",
                  gridTemplateColumns: "230px 1fr 156px",
                  alignItems: "center",
                  gap: 14,
                }}
                title={`${mc.model_id}\n参与 ${mc.session_count} 会话（独立 ${mc.solo_session_count}）`}
              >
                <div style={{ display: "flex", alignItems: "center", gap: 9, minWidth: 0 }}>
                  <VendorIcon model={mc.model_id} size={16} />
                  <div style={{ minWidth: 0 }}>
                    <div
                      style={{
                        fontWeight: 600,
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                    >
                      {mc.display_name}
                    </div>
                    <div
                      className="tcer-num"
                      style={{ fontSize: 11, color: "var(--fg-muted)" }}
                    >
                      {mc.session_count} 会话
                      {mc.mixed_only ? " (混用)" : ` (独立 ${mc.solo_session_count})`}
                    </div>
                  </div>
                </div>

                <div style={{ display: "flex", flexDirection: "column", gap: 5 }}>
                  <div
                    className="share-bar-track"
                    style={{ height: 7 }}
                    title={`成本占比 ${costPct.toFixed(1)}%`}
                  >
                    <div
                      className="share-bar-fill"
                      style={{
                        width: `${costPct}%`,
                        background: "var(--accent-native)",
                      }}
                    />
                  </div>
                  <div
                    className="share-bar-track"
                    style={{ height: 5 }}
                    title={`Token 占比 ${tokPct.toFixed(1)}%`}
                  >
                    <div
                      className="share-bar-fill"
                      style={{
                        width: `${tokPct}%`,
                        background: "var(--accent-orch)",
                      }}
                    />
                  </div>
                </div>

                <div className="tcer-num" style={{ textAlign: "right", fontSize: 12 }}>
                  <div className="metric-val-cost" style={{ fontWeight: 600 }}>
                    ${mc.cost.toFixed(2)} ({costPct.toFixed(1)}%)
                  </div>
                  <div style={{ color: "var(--fg-muted)", fontSize: 11 }}>
                    Token {tokPct.toFixed(1)}%
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      </div>

      {/* Per-Group SSOT Model Matrices */}
      {schema.model_groups.map((g) => {
        const cols: MetricDef[] =
          g.subgroups && g.subgroups.length > 0
            ? g.subgroups.flatMap((sg) => sg.metrics)
            : g.metrics;
        return (
          <div key={g.id} className="data-table-wrap">
            <div
              style={{
                padding: "9px 14px",
                borderBottom: "1px solid var(--border-subtle)",
                fontWeight: 600,
                background: "var(--bg-2)",
              }}
            >
              {g.name}
            </div>
            <table className="data-table">
              <thead>
                <tr>
                  <th style={{ minWidth: 196 }}>模型</th>
                  {cols.map((m) => (
                    <th key={m.key} className="num" title={m.tip}>
                      {m.name}
                      {m.unit ? ` (${m.unit})` : ""}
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
                        title={row.comparison.model_id}
                      >
                        <VendorIcon model={row.comparison.model_id} size={15} />
                        <div>
                          <div style={{ fontWeight: 600 }}>
                            {row.comparison.display_name}
                          </div>
                          <div
                            className="tcer-mono"
                            style={{ fontSize: 10.5, color: "var(--fg-muted)" }}
                          >
                            {row.comparison.model_id}
                          </div>
                        </div>
                      </div>
                    </td>
                    {cols.map((m) => {
                      const val = row.display_values[m.key] ?? "-";
                      const isNa = val === "不适用";
                      return (
                        <td
                          key={m.key}
                          className={`num ${
                            isNa
                              ? ""
                              : m.level === "compound"
                                ? "metric-val-compound"
                                : m.fmt === "money"
                                  ? "metric-val-cost"
                                  : "metric-val-basic"
                          }`}
                        >
                          {isNa ? (
                            <span className="metric-val-na">不适用</span>
                          ) : (
                            val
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
          <span style={{ color: "var(--fg-muted)", fontSize: 12 }}>
            {open ? "▾" : "▸"}
          </span>
          <span style={{ fontWeight: 600, fontSize: 13 }}>
            统计口径词典 ({notes.length})
          </span>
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
                {n.name}
              </div>
              <div
                style={{
                  fontSize: 12,
                  color: "var(--fg-secondary)",
                  lineHeight: 1.55,
                }}
              >
                {n.explanation}
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

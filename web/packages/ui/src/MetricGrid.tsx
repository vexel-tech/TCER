import React, { useImperativeHandle, useMemo, useRef, useState } from "react";
import { Badge, KpiCard } from "./primitives";
import type {
  ConceptNote,
  MetricDef,
  MetricGroup,
  MetricSchemaBundle,
  ModelRowDto,
} from "./types";

interface InspectedMetric {
  groupId: string;
  metric: MetricDef;
}

interface MetricInspectorHandle {
  inspect: (next: InspectedMetric) => void;
}

const MetricInspectorBar = React.forwardRef<MetricInspectorHandle>(
  function MetricInspectorBar(_props, ref) {
    const [inspected, setInspected] = useState<InspectedMetric | null>(null);

    useImperativeHandle(
      ref,
      () => ({
        inspect: (next: InspectedMetric) => {
          setInspected((prev) =>
            prev?.metric.key === next.metric.key ? prev : next,
          );
        },
      }),
      [],
    );

    const flatTip = inspected
      ? inspected.metric.tip.replace(/\s+/g, " ").trim()
      : "";

    return (
      <div
        className="metric-inspector-bar"
        title={inspected ? inspected.metric.tip : undefined}
      >
        {inspected ? (
          <div className="metric-inspector-content">
            <div className="metric-inspector-head">
              <Badge tone="neutral">{inspected.groupId}</Badge>
              <strong style={{ color: "var(--fg-white)", fontSize: 12.5 }}>
                {inspected.metric.name}
              </strong>
              {inspected.metric.unit && (
                <span style={{ color: "var(--fg-muted)", fontSize: 11.5 }}>
                  ({inspected.metric.unit})
                </span>
              )}
              <Badge
                tone={inspected.metric.level === "compound" ? "warn" : "native"}
              >
                {inspected.metric.level === "compound" ? "参考值" : "实测值"}
              </Badge>
            </div>
            <div className="metric-inspector-tip">{flatTip}</div>
          </div>
        ) : (
          <div className="metric-inspector-content">
            <div className="metric-inspector-head">
              <span
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 6,
                  color: "var(--fg-primary)",
                  fontSize: 12,
                }}
              >
                <span style={{ color: "var(--metric-basic)", fontSize: 10 }}>
                  ●
                </span>
                白色数值为实测真值
              </span>
              <span
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 6,
                  color: "var(--fg-primary)",
                  fontSize: 12,
                  marginLeft: 12,
                }}
              >
                <span style={{ color: "var(--metric-compound)", fontSize: 10 }}>
                  ●
                </span>
                琥珀色数值含参考基准
              </span>
            </div>
            <div className="metric-inspector-tip">
              鼠标移至下方任意指标卡片可查看计算口径与详细说明
            </div>
          </div>
        )}
      </div>
    );
  },
);

function buildMetricLookup(groups: MetricGroup[]): Record<string, MetricDef> {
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
        const isApprox = schema.approx_keys.includes(k);
        const sentimentLabel =
          def.sentiment === "up"
            ? "↑ 越高越好"
            : def.sentiment === "down"
              ? "↓ 越低越好"
              : undefined;
        return (
          <KpiCard
            key={k}
            label={def.name}
            value={val}
            compound={def.level === "compound" || def.fmt === "money"}
            tip={`${def.tip}${def.unit ? `（单位：${def.unit}）` : ""}`}
            sub={[def.unit, sentimentLabel, isApprox ? "估算值" : undefined]
              .filter(Boolean)
              .join("   ")}
            badge={
              def.level === "compound" ? (
                <Badge tone="warn" title="包含基准或拟合参数，仅供横向参考">
                  参考值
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
}: {
  schema: MetricSchemaBundle;
  displayValues: Record<string, string>;
  onSelectMetric?: (metric: MetricDef) => void;
}) {
  const [activeGroup, setActiveGroup] = useState<string>("all");
  const [search, setSearch] = useState<string>("");
  const [hideEmpty, setHideEmpty] = useState<boolean>(false);
  const [showTips, setShowTips] = useState<boolean>(false);
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>({});
  const inspectorRef = useRef<MetricInspectorHandle | null>(null);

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

  const toggleCollapse = (gid: string) => {
    setCollapsedGroups((prev) => ({ ...prev, [gid]: !prev[gid] }));
  };

  const renderMetricCell = (groupId: string, m: MetricDef) => {
    const val = displayValues[m.key] ?? "-";
    const isNa = val === schema.unsupported_label || val === "不适用";
    const isDash = val === "-";
    const isCompound = m.level === "compound";
    const isMoney = m.fmt === "money" && !isNa && !isDash;
    const isApprox = approxSet.has(m.key);
    const sentimentText =
      m.sentiment === "up" ? "↑" : m.sentiment === "down" ? "↓" : "";

    return (
      <div
        key={m.key}
        className={`metric-cell ${isNa || isDash ? "metric-cell-dim" : ""}`}
        style={{ cursor: onSelectMetric ? "pointer" : "default" }}
        onPointerEnter={() => inspectorRef.current?.inspect({ groupId, metric: m })}
        onClick={() => {
          inspectorRef.current?.inspect({ groupId, metric: m });
          onSelectMetric?.(m);
        }}
      >
        <div className="metric-cell-top">
          <span
            style={{
              fontWeight: 500,
              color: "var(--fg-secondary)",
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
            }}
          >
            {m.name}
            {isApprox ? " ≈" : ""}
          </span>
          <span
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 4,
              flexShrink: 0,
            }}
          >
            {m.unit && (
              <span style={{ fontSize: 10.5, color: "var(--fg-muted)" }}>
                {m.unit}
              </span>
            )}
            {sentimentText && (
              <span
                style={{
                  fontSize: 10.5,
                  color:
                    m.sentiment === "up"
                      ? "var(--accent-success)"
                      : "var(--accent-cyan)",
                }}
              >
                {sentimentText}
              </span>
            )}
          </span>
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
        {showTips && <div className="metric-cell-tip">{m.tip}</div>}
      </div>
    );
  };

  return (
    <div>
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 10,
          flexWrap: "wrap",
          marginBottom: 10,
        }}
      >
        <div className="seg-tabs" style={{ flexWrap: "wrap" }}>
          <button
            type="button"
            className={`seg-tab ${activeGroup === "all" ? "active" : ""}`}
            onClick={() => setActiveGroup("all")}
          >
            全部 6 组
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

        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <button
            type="button"
            className={`btn btn-sm ${hideEmpty ? "btn-primary" : ""}`}
            title="隐藏当前会话未触发或数据源不适用的空指标项"
            onClick={() => setHideEmpty((v) => !v)}
          >
            {hideEmpty ? "已过滤空项" : "仅看有效值"}
          </button>
          <button
            type="button"
            className={`btn btn-sm ${showTips ? "btn-orch" : ""}`}
            onClick={() => setShowTips((v) => !v)}
          >
            {showTips ? "收起说明" : "展开说明"}
          </button>
          <input
            type="search"
            className="input"
            placeholder="搜索指标名称或说明…"
            style={{ width: 185, padding: "4.5px 9px" }}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
        </div>
      </div>

      <MetricInspectorBar ref={inspectorRef} />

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
                      fontSize: 12,
                      width: 12,
                      display: "inline-block",
                    }}
                  >
                    {isCollapsed ? "▸" : "▾"}
                  </span>
                  <Badge tone="neutral">{g.id}</Badge>
                  <span style={{ fontWeight: 600, fontSize: 13.5 }}>
                    {g.name}
                  </span>
                </div>
                <span
                  className="tcer-num"
                  style={{ fontSize: 11.5, color: "var(--fg-muted)" }}
                >
                  有效 {g.activeCount} / {g.totalCount} 项
                </span>
              </button>

              {!isCollapsed && (
                <div className="metric-group-body">
                  {g.subgroups && g.subgroups.length > 0 ? (
                    <div
                      style={{
                        display: "flex",
                        flexDirection: "column",
                        gap: 12,
                      }}
                    >
                      {g.subgroups.map((sg) => (
                        <div key={sg.name}>
                          <div
                            style={{
                              fontSize: 11.5,
                              fontWeight: 600,
                              color: "var(--fg-secondary)",
                              marginBottom: 6,
                              paddingLeft: 2,
                            }}
                          >
                            {sg.name}
                          </div>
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
        当前范围暂无模型计费记录。
      </div>
    );
  }

  const anyMixedOnly = models.some((m) => m.comparison.mixed_only);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      {anyMixedOnly && (
        <div
          className="card"
          style={{
            borderColor: "rgba(245, 158, 11, 0.3)",
            background: "rgba(245, 158, 11, 0.07)",
            fontSize: 12,
            color: "#fde68a",
          }}
        >
          <strong>模型对比归因说明（不变量 #23）</strong>：Token、成本与缓存按逐消息{" "}
          <code>per_model</code> 精确归因；代码效率与质量/行为指标仅统计「单模型独立会话」（绝不按
          Token 占比强行分摊混用会话，仅在混合会话中出现的模型标记为「不适用」）。
        </div>
      )}

      {/* Share Overview Bar (with Explicit Dual-Bar Legend) */}
      <div className="card">
        <div className="card-header">
          <h3 className="card-title">模型成本与用量份额分布</h3>
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 14,
              fontSize: 11.5,
              color: "var(--fg-secondary)",
            }}
          >
            <span>
              <i style={{ color: "var(--accent-native)", fontStyle: "normal" }}>
                ■
              </i>{" "}
              计费成本份额
            </span>
            <span>
              <i style={{ color: "var(--accent-orch)", fontStyle: "normal" }}>
                ■
              </i>{" "}
              Token 用量份额
            </span>
          </div>
        </div>
        <div style={{ display: "flex", flexDirection: "column", gap: 11 }}>
          {models.map((row) => {
            const mc = row.comparison;
            const costPct = Math.max(0, Math.min(100, mc.cost_share));
            const tokPct = Math.max(0, Math.min(100, mc.token_share));
            return (
              <div
                key={mc.model_id}
                style={{
                  display: "grid",
                  gridTemplateColumns: "220px 1fr 160px",
                  alignItems: "center",
                  gap: 14,
                }}
              >
                <div style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                  <div style={{ fontWeight: 600 }}>{mc.display_name}</div>
                  <div style={{ fontSize: 11, color: "var(--fg-muted)" }}>
                    {mc.session_count} 会话（独立 {mc.solo_session_count}
                    {mc.mixed_only ? "，仅混用" : ""}）
                  </div>
                </div>
                <div style={{ display: "flex", flexDirection: "column", gap: 5 }}>
                  <div
                    style={{
                      height: 7,
                      borderRadius: 4,
                      background: "rgba(255,255,255,0.055)",
                      overflow: "hidden",
                    }}
                    title={`计费成本占比 ${costPct.toFixed(1)}%`}
                  >
                    <div
                      style={{
                        width: `${costPct}%`,
                        height: "100%",
                        background: "var(--accent-native)",
                      }}
                    />
                  </div>
                  <div
                    style={{
                      height: 5,
                      borderRadius: 4,
                      background: "rgba(255,255,255,0.045)",
                      overflow: "hidden",
                    }}
                    title={`Token 用量占比 ${tokPct.toFixed(1)}%`}
                  >
                    <div
                      style={{
                        width: `${tokPct}%`,
                        height: "100%",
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
                    用量占比 {tokPct.toFixed(1)}%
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
                  <th style={{ minWidth: 190 }}>模型</th>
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
                      <div style={{ fontWeight: 600 }}>
                        {row.comparison.display_name}
                      </div>
                      <div
                        className="tcer-mono"
                        style={{ fontSize: 11, color: "var(--fg-muted)" }}
                      >
                        {row.comparison.model_id}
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
          <span style={{ fontWeight: 600, fontSize: 13.5 }}>
            统计口径与计量守恒说明 ({notes.length})
          </span>
        </div>
        <span style={{ fontSize: 11.5, color: "var(--fg-muted)" }}>
          {open ? "点击收起" : "点击展开完整口径词典"}
        </span>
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

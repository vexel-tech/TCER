import React, { useMemo, useState } from "react";
import { Badge, KpiCard } from "./primitives";
import type {
  ConceptNote,
  MetricDef,
  MetricGroup,
  MetricSchemaBundle,
  ModelRowDto,
} from "./types";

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
      : ["net_loc", "cost", "tcer", "cpe", "chr", "churn_ratio", "tool_error_rate"];

  return (
    <div className="kpi-grid">
      {keys.map((k) => {
        const def = lookup[k];
        if (!def) return null;
        const val = displayValues[k] ?? "-";
        const isApprox = schema.approx_keys.includes(k);
        const sentimentLabel =
          def.sentiment === "up"
            ? "↑ 越高越优"
            : def.sentiment === "down"
              ? "↓ 越低越优"
              : undefined;
        return (
          <KpiCard
            key={k}
            label={def.name}
            value={val}
            compound={def.level === "compound"}
            tip={`${def.tip}${def.unit ? `（单位：${def.unit}）` : ""}`}
            sub={[def.unit, sentimentLabel, isApprox ? "估算值" : undefined]
              .filter(Boolean)
              .join(" · ")}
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
  const [showTips, setShowTips] = useState<boolean>(false);

  const q = search.trim().toLowerCase();
  const approxSet = useMemo(() => new Set(schema.approx_keys), [schema.approx_keys]);

  const filteredGroups = useMemo(() => {
    return schema.groups
      .filter((g) => activeGroup === "all" || g.id === activeGroup)
      .map((g) => {
        const matchMetric = (m: MetricDef) => {
          if (!q) return true;
          return (
            m.name.toLowerCase().includes(q) ||
            m.key.toLowerCase().includes(q) ||
            m.tip.toLowerCase().includes(q)
          );
        };
        if (g.subgroups && g.subgroups.length > 0) {
          const sgs = g.subgroups
            .map((sg) => ({
              ...sg,
              metrics: sg.metrics.filter(matchMetric),
            }))
            .filter((sg) => sg.metrics.length > 0);
          return { ...g, subgroups: sgs, metrics: [] };
        }
        return { ...g, metrics: g.metrics.filter(matchMetric), subgroups: null };
      })
      .filter(
        (g) =>
          g.metrics.length > 0 ||
          (g.subgroups !== null && g.subgroups.length > 0),
      );
  }, [schema.groups, activeGroup, q]);

  const renderMetricCell = (m: MetricDef) => {
    const val = displayValues[m.key] ?? "-";
    const isNa = val === schema.unsupported_label || val === "不适用";
    const isCompound = m.level === "compound";
    const isApprox = approxSet.has(m.key);
    const sentimentText =
      m.sentiment === "up" ? "↑" : m.sentiment === "down" ? "↓" : "";

    return (
      <div
        key={m.key}
        className="metric-cell"
        title={`${m.name}${m.unit ? ` (${m.unit})` : ""}\n${m.tip}`}
        style={{ cursor: onSelectMetric ? "pointer" : "default" }}
        onClick={() => onSelectMetric?.(m)}
      >
        <div className="metric-cell-top">
          <span style={{ fontWeight: 500, color: "var(--fg-secondary)" }}>
            {m.name}
            {isApprox ? " ≈" : ""}
          </span>
          <span style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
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
            isNa ? "" : isCompound ? "metric-val-compound" : "metric-val-basic"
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
          gap: 12,
          flexWrap: "wrap",
          marginBottom: 12,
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

        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
          <span style={{ fontSize: 11.5, color: "var(--fg-muted)" }}>
            <span style={{ color: "var(--metric-basic)", fontWeight: 600 }}>●</span>{" "}
            白色=实测真值{" "}
            <span
              style={{
                color: "var(--metric-compound)",
                fontWeight: 600,
                marginLeft: 6,
              }}
            >
              ●
            </span>{" "}
            琥珀色=含基准参考
          </span>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => setShowTips((v) => !v)}
          >
            {showTips ? "隐藏释义" : "展开释义"}
          </button>
          <input
            type="search"
            className="input"
            placeholder="搜索指标名称、缩写或口径…"
            style={{ width: 210 }}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
        </div>
      </div>

      <div className="metric-groups-stack">
        {filteredGroups.map((g) => (
          <div key={g.id} className="card">
            <div className="card-header">
              <h3 className="card-title">
                <Badge tone="neutral">{g.id}</Badge>
                <span>{g.name}</span>
              </h3>
            </div>
            {g.subgroups && g.subgroups.length > 0 ? (
              <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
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
                      {sg.metrics.map(renderMetricCell)}
                    </div>
                  </div>
                ))}
              </div>
            ) : (
              <div className="metric-subgrid">{g.metrics.map(renderMetricCell)}</div>
            )}
          </div>
        ))}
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
            borderColor: "rgba(245, 158, 11, 0.35)",
            background: "rgba(245, 158, 11, 0.08)",
            fontSize: 12,
            color: "#fde68a",
          }}
        >
          <strong>模型对比归因说明（不变量 #23）</strong>：Token、成本与缓存按逐消息{" "}
          <code>per_model</code> 精确归因；代码效率与质量/行为指标仅统计「单模型独立会话」（绝不按
          Token 占比强行分摊混用会话，仅在混合会话中出现的模型标记为「不适用」）。
        </div>
      )}

      {/* Share Overview Bar */}
      <div className="card">
        <div className="card-header">
          <h3 className="card-title">模型成本与用量份额分布</h3>
        </div>
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          {models.map((row) => {
            const mc = row.comparison;
            const costPct = Math.max(0, Math.min(100, mc.cost_share * 100));
            const tokPct = Math.max(0, Math.min(100, mc.token_share * 100));
            return (
              <div
                key={mc.model_id}
                style={{
                  display: "grid",
                  gridTemplateColumns: "220px 1fr 150px",
                  alignItems: "center",
                  gap: 12,
                }}
              >
                <div style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                  <div style={{ fontWeight: 600 }}>{mc.display_name}</div>
                  <div style={{ fontSize: 11, color: "var(--fg-muted)" }}>
                    {mc.session_count} 会话（独立 {mc.solo_session_count}）
                    {mc.mixed_only ? " · 仅混用" : ""}
                  </div>
                </div>
                <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                  <div
                    style={{
                      height: 7,
                      borderRadius: 4,
                      background: "rgba(255,255,255,0.06)",
                      overflow: "hidden",
                    }}
                    title={`成本占比 ${costPct.toFixed(1)}%`}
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
                      background: "rgba(255,255,255,0.05)",
                      overflow: "hidden",
                    }}
                    title={`Token 占比 ${tokPct.toFixed(1)}%`}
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
                  <div>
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
                padding: "10px 14px",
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
                  <th>模型</th>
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
  if (!notes || notes.length === 0) return null;
  return (
    <div className="card" style={{ marginTop: 14 }}>
      <div className="card-header">
        <h3 className="card-title">统计口径与计量说明</h3>
      </div>
      <div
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
              background: "rgba(11, 13, 18, 0.45)",
              border: "1px solid var(--border-subtle)",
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
                lineHeight: 1.5,
              }}
            >
              {n.explanation}
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}

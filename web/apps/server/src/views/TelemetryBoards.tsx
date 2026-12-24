import React, { useEffect, useMemo, useState } from "react";
import {
  Badge,
  BubbleScatterChart,
  Drawer,
  EmptyState,
  KpiCard,
  MarkdownBlock,
  SessionTrendChart,
  SourceBadge,
} from "@tcer/ui";
import { serverApi, type GlobalFilters } from "../api";

function num(v: unknown, digits = 2): string {
  if (v === null || v === undefined || Number.isNaN(Number(v))) return "-";
  const n = Number(v);
  if (Number.isInteger(n) && digits === 0) return n.toLocaleString();
  return n.toFixed(digits);
}

function pct(v: unknown): string {
  if (v === null || v === undefined || Number.isNaN(Number(v))) return "-";
  return `${(Number(v) * 100).toFixed(1)}%`;
}

function money(v: unknown): string {
  if (v === null || v === undefined || Number.isNaN(Number(v))) return "-";
  return `$${Number(v).toFixed(2)}`;
}

function fmtDayLabel(d: Record<string, unknown>): string {
  if (d.day || d.date) return String(d.day ?? d.date);
  const ts = Number(d.ts ?? 0);
  if (ts > 0) {
    const ms = ts > 1e11 ? ts : ts * 1000;
    return new Date(ms).toLocaleDateString("zh-CN", {
      month: "2-digit",
      day: "2-digit",
    });
  }
  return "-";
}

function severityBadge(sev: string): {
  label: string;
  tone: "danger" | "warn" | "native" | "success";
} {
  switch (sev) {
    case "high":
      return { label: "告警", tone: "danger" };
    case "medium":
      return { label: "预警", tone: "warn" };
    case "low":
      return { label: "关注", tone: "native" };
    default:
      return { label: "健康", tone: "success" };
  }
}

function weakKindLabel(k: string): string {
  switch (k) {
    case "high_churn":
    case "churn_ratio":
      return "高返工率";
    case "tool_error":
    case "tool_error_rate":
      return "高工具错误率";
    case "low_rbw":
    case "read_before_write":
      return "先读后写偏低";
    case "low_chr":
      return "缓存命中偏低";
    default:
      return k;
  }
}

/* ==========================================================================
   1. 项目总览 (Projects ROI & Penetration Board)
   ========================================================================== */

export function ProjectsBoard({ filters }: { filters: GlobalFilters }) {
  const [data, setData] = useState<Record<string, unknown> | null>(null);
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    setLoading(true);
    serverApi
      .projects(filters)
      .then(setData)
      .catch(() => {})
      .finally(() => setLoading(false));
  }, [filters]);

  if (loading && !data) {
    return <div className="card">正在加载项目投入产出与渗透率看板…</div>;
  }
  const kpis = (data?.kpis as Record<string, unknown>) || {};
  const projects = (data?.projects as Record<string, unknown>[]) || [];
  const outliers = (data?.outliers as Record<string, unknown>[]) || [];

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      <div className="kpi-grid">
        <KpiCard
          label="活跃工程项目"
          value={String(kpis.total_projects ?? 0)}
          sub={`本周期新增活跃 ${String(kpis.new_active ?? 0)}`}
        />
        <KpiCard
          label="平均 AI 渗透率"
          value={pct(kpis.mean_penetration)}
          sub={
            kpis.penetration_mom !== null && kpis.penetration_mom !== undefined
              ? `环比 ${(Number(kpis.penetration_mom) * 100).toFixed(1)}%`
              : undefined
          }
        />
        <KpiCard
          label="综合投入产出比"
          value={
            kpis.blended_roi !== null && kpis.blended_roi !== undefined
              ? `${num(kpis.blended_roi, 1)}x`
              : "-"
          }
          compound
          sub="估算节省工时价值 / Token 计费成本"
        />
        <KpiCard
          label="项目间效率离散度"
          value={
            kpis.efficiency_variance !== null &&
            kpis.efficiency_variance !== undefined
              ? `${num(kpis.efficiency_variance, 1)}%`
              : "-"
          }
        />
      </div>

      {outliers.length > 0 && (
        <div className="card">
          <div className="card-header">
            <h3 className="card-title">显著偏离均值项目 (|z| ≥ 1.5σ)</h3>
          </div>
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(260px, 1fr))",
              gap: 10,
            }}
          >
            {outliers.map((o, i) => (
              <div
                key={i}
                style={{
                  padding: "10px 12px",
                  borderRadius: 8,
                  background: "var(--bg-1)",
                  border: "1px solid var(--border-subtle)",
                }}
              >
                <div
                  style={{
                    display: "flex",
                    justifyContent: "space-between",
                    marginBottom: 4,
                  }}
                >
                  <strong>{String(o.project ?? "")}</strong>
                  <Badge tone={o.over ? "success" : "warn"}>
                    z = {num(o.z, 2)}
                  </Badge>
                </div>
                <div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                  回报倍数 {num(o.roi, 1)}x{o.reason ? `，${String(o.reason)}` : ""}
                </div>
              </div>
            ))}
          </div>
        </div>
      )}

      {projects.length > 0 ? (
        <>
          <BubbleScatterChart
            title="各项目 AI 渗透率 vs 投入产出倍数（气泡大小 = 会话规模）"
            xLabel="AI 渗透率 (%)"
            yLabel="产出回报倍数"
            points={projects
              .filter((p) => p.penetration !== null && p.roi !== null)
              .map((p) => ({
                x: Number(p.penetration ?? 0) * 100,
                y: Number(p.roi ?? 0),
                size: Math.max(6, Math.min(18, Math.sqrt(Number(p.sessions ?? 1)) * 2.5)),
                label: String(p.project ?? "-"),
              }))}
          />

          <div className="data-table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>项目名称</th>
                  <th>主力模型</th>
                  <th className="num">会话数</th>
                  <th className="num">渗透率</th>
                  <th className="num">净增代码行</th>
                  <th className="num">计费成本</th>
                  <th className="num">TCER</th>
                  <th className="num">返工率</th>
                  <th className="num">估算节省工时</th>
                  <th className="num">回报倍数</th>
                </tr>
              </thead>
              <tbody>
                {projects.map((p, i) => (
                  <tr key={i}>
                    <td style={{ fontWeight: 600 }}>{String(p.project ?? "-")}</td>
                    <td className="tcer-mono" style={{ fontSize: 11.5 }}>
                      {String(p.primary_model ?? "-")}
                    </td>
                    <td className="num">{num(p.sessions, 0)}</td>
                    <td className="num">{pct(p.penetration)}</td>
                    <td className="num">{num(p.net_loc, 0)}</td>
                    <td className="num" style={{ color: "var(--metric-cost)" }}>
                      {money(p.cost_usd)}
                    </td>
                    <td className="num">{num(p.tcer, 2)}</td>
                    <td className="num">{pct(p.churn_ratio)}</td>
                    <td className="num metric-val-compound">
                      {p.hours_saved !== null ? `${num(p.hours_saved, 1)} h` : "-"}
                    </td>
                    <td className="num metric-val-compound">
                      {p.roi !== null ? `${num(p.roi, 1)}x` : "-"}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </>
      ) : (
        <EmptyState
          title="暂无团队上传项目记录"
          description="桌面端配置服务端地址与上传令牌后，上传的汇总或会话明细将实时呈现在此处。"
        />
      )}
    </div>
  );
}

/* ==========================================================================
   2. 投入产出 (Executive Spend & Output Board)
   ========================================================================== */

export function ExecBoard({ filters }: { filters: GlobalFilters }) {
  const [data, setData] = useState<Record<string, unknown> | null>(null);

  useEffect(() => {
    serverApi.exec(filters).then(setData).catch(() => {});
  }, [filters]);

  if (!data) return <div className="card">正在汇总团队投入产出…</div>;
  const kpis = (data.kpis as Record<string, Record<string, unknown>>) || {};
  const cache = (data.cache as Record<string, unknown>) || {};
  const trend = (data.trend as Record<string, unknown>[]) || [];
  const projects = (data.projects as Record<string, unknown>[]) || [];

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      <div className="kpi-grid">
        <KpiCard
          label="团队总成本"
          value={money(kpis.cost_usd?.value)}
          sub={`上期 ${money(kpis.cost_usd?.prev)}`}
        />
        <KpiCard
          label="净增代码产出"
          value={num(kpis.net_loc?.value, 0)}
          sub={`上期 ${num(kpis.net_loc?.prev, 0)} 行`}
        />
        <KpiCard
          label="千行代码成本"
          value={
            kpis.cpe?.value !== null && kpis.cpe?.value !== undefined
              ? `$${Number(kpis.cpe.value).toFixed(2)}`
              : "-"
          }
          sub="计费总成本 / 千行净增代码"
        />
        <KpiCard
          label="团队综合 TCER"
          value={num(kpis.tcer?.value, 2)}
          sub="Σ净增行 / Σ百万有效 Token"
        />
        <KpiCard
          label="缓存命中率 / 节省"
          value={pct(cache.chr)}
          sub={`缓存杠杆节省 ${money(cache.saved_usd)}`}
        />
      </div>

      {trend.length > 0 && (
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(380px, 1fr))",
            gap: 14,
          }}
        >
          <SessionTrendChart
            title="每日 Token 计费投入趋势 (USD)"
            unit="USD"
            color="#f59e0b"
            points={trend.map((d) => ({
              label: fmtDayLabel(d),
              value: Number(d.cost_usd ?? 0),
              sub: `净增 ${num(d.net_loc, 0)} 行`,
            }))}
          />
          <SessionTrendChart
            title="每日净增代码产出趋势 (行)"
            unit="行"
            color="#22c55e"
            points={trend.map((d) => ({
              label: fmtDayLabel(d),
              value: Number(d.net_loc ?? 0),
            }))}
          />
        </div>
      )}

      {projects.length > 0 && (
        <div className="data-table-wrap">
          <table className="data-table">
            <thead>
              <tr>
                <th>项目</th>
                <th className="num">会话数</th>
                <th className="num">成本 (USD)</th>
                <th className="num">成本占比</th>
                <th className="num">净增行</th>
                <th className="num">千行成本</th>
                <th className="num">TCER</th>
              </tr>
            </thead>
            <tbody>
              {projects.map((p, i) => (
                <tr key={i}>
                  <td style={{ fontWeight: 600 }}>{String(p.project ?? p.key ?? "-")}</td>
                  <td className="num">{num(p.sessions, 0)}</td>
                  <td className="num" style={{ color: "var(--metric-cost)" }}>
                    {money(p.cost_usd)}
                  </td>
                  <td className="num">{pct(p.cost_share)}</td>
                  <td className="num">{num(p.net_loc, 0)}</td>
                  <td className="num">
                    {p.cpe !== null && p.cpe !== undefined
                      ? `$${Number(p.cpe).toFixed(2)}`
                      : "-"}
                  </td>
                  <td className="num">{num(p.tcer, 2)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

/* ==========================================================================
   3. 工程效能 (Engineering Quality & Adoption Board)
   ========================================================================== */

type PeopleSortKey = "sessions" | "net_loc" | "cost_usd" | "tcer" | "churn_ratio";

export function EngineeringBoard({ filters }: { filters: GlobalFilters }) {
  const [data, setData] = useState<Record<string, unknown> | null>(null);
  const [sortKey, setSortKey] = useState<PeopleSortKey>("net_loc");
  const [sortDesc, setSortDesc] = useState<boolean>(true);

  useEffect(() => {
    serverApi.engineering(filters).then(setData).catch(() => {});
  }, [filters]);

  const people = (data?.people as Record<string, unknown>[]) || [];
  const sortedPeople = useMemo(() => {
    const arr = [...people];
    arr.sort((a, b) => {
      const av = Number(a[sortKey] ?? -Infinity);
      const bv = Number(b[sortKey] ?? -Infinity);
      return sortDesc ? bv - av : av - bv;
    });
    return arr;
  }, [people, sortKey, sortDesc]);

  if (!data) return <div className="card">正在计算工程质量矩阵…</div>;
  const kpis = (data.kpis as Record<string, Record<string, unknown>>) || {};
  const models = (data.models as Record<string, unknown>[]) || [];
  const weakSpots = (data.weak_spots as Record<string, unknown>[]) || [];

  const toggleSort = (k: PeopleSortKey) => {
    if (sortKey === k) setSortDesc((d) => !d);
    else {
      setSortKey(k);
      setSortDesc(true);
    }
  };

  const sortArrow = (k: PeopleSortKey) =>
    sortKey === k ? (sortDesc ? " ▾" : " ▴") : "";

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      <div className="kpi-grid">
        <KpiCard
          label="活跃工程师"
          value={num(kpis.active_people?.value ?? people.length, 0)}
        />
        <KpiCard
          label="总会话数"
          value={num(kpis.sessions?.value, 0)}
        />
        <KpiCard
          label="团队自返工率"
          value={pct(kpis.churn_ratio?.value)}
        />
        <KpiCard
          label="工具调用错误率"
          value={pct(kpis.tool_error_rate?.value)}
        />
        <KpiCard
          label="先读后写率"
          value={pct(kpis.read_before_write?.value)}
        />
      </div>

      {weakSpots.length > 0 && (
        <div className="card">
          <div className="card-header">
            <h3 className="card-title">工程质量薄弱点聚焦</h3>
          </div>
          <div style={{ display: "flex", gap: 10, flexWrap: "wrap" }}>
            {weakSpots.map((w, idx) => (
              <Badge key={idx} tone="warn">
                {weakKindLabel(String(w.label ?? w.kind ?? ""))}:{" "}
                {String(w.target ?? w.key ?? "")} ({pct(w.value)})
              </Badge>
            ))}
          </div>
        </div>
      )}

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(420px, 1fr))",
          gap: 14,
        }}
      >
        <div className="data-table-wrap">
          <div
            style={{
              padding: "10px 14px",
              fontWeight: 600,
              borderBottom: "1px solid var(--border-subtle)",
              display: "flex",
              justifyContent: "space-between",
              alignItems: "center",
            }}
          >
            <span>成员协作效率矩阵 ({people.length})</span>
            <span style={{ fontSize: 11, color: "var(--fg-muted)", fontWeight: 400 }}>
              点击表头排序
            </span>
          </div>
          <table className="data-table">
            <thead>
              <tr>
                <th>成员</th>
                <th
                  className="num"
                  style={{ cursor: "pointer" }}
                  onClick={() => toggleSort("sessions")}
                >
                  会话{sortArrow("sessions")}
                </th>
                <th
                  className="num"
                  style={{ cursor: "pointer" }}
                  onClick={() => toggleSort("net_loc")}
                >
                  净增行{sortArrow("net_loc")}
                </th>
                <th
                  className="num"
                  style={{ cursor: "pointer" }}
                  onClick={() => toggleSort("cost_usd")}
                >
                  成本{sortArrow("cost_usd")}
                </th>
                <th
                  className="num"
                  style={{ cursor: "pointer" }}
                  onClick={() => toggleSort("tcer")}
                >
                  TCER{sortArrow("tcer")}
                </th>
                <th
                  className="num"
                  style={{ cursor: "pointer" }}
                  onClick={() => toggleSort("churn_ratio")}
                >
                  返工率{sortArrow("churn_ratio")}
                </th>
              </tr>
            </thead>
            <tbody>
              {sortedPeople.map((p, i) => (
                <tr key={i}>
                  <td style={{ fontWeight: 600 }}>
                    {String(p.display ?? p.person ?? p.key ?? "-")}
                  </td>
                  <td className="num">{num(p.sessions, 0)}</td>
                  <td className="num">{num(p.net_loc, 0)}</td>
                  <td className="num" style={{ color: "var(--metric-cost)" }}>
                    {money(p.cost_usd)}
                  </td>
                  <td className="num">{num(p.tcer, 2)}</td>
                  <td className="num">{pct(p.churn_ratio)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>

        <div className="data-table-wrap">
          <div
            style={{
              padding: "10px 14px",
              fontWeight: 600,
              borderBottom: "1px solid var(--border-subtle)",
            }}
          >
            模型实战效能排行 ({models.length})
          </div>
          <table className="data-table">
            <thead>
              <tr>
                <th>模型</th>
                <th className="num">会话</th>
                <th className="num">成本</th>
                <th className="num">缓存命中</th>
                <th className="num">TCER</th>
                <th className="num">错误率</th>
              </tr>
            </thead>
            <tbody>
              {models.map((m, i) => (
                <tr key={i}>
                  <td className="tcer-mono" style={{ fontSize: 11.5 }}>
                    {String(m.display ?? m.model ?? m.key ?? "-")}
                  </td>
                  <td className="num">{num(m.sessions, 0)}</td>
                  <td className="num" style={{ color: "var(--metric-cost)" }}>
                    {money(m.cost_usd)}
                  </td>
                  <td className="num">{pct(m.chr)}</td>
                  <td className="num">{num(m.tcer, 2)}</td>
                  <td className="num">{pct(m.tool_error_rate)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </div>
    </div>
  );
}

/* ==========================================================================
   4. 问题诊断 & 分层 Bootstrap 决策实验室 (Diagnosis & Decision Lab)
   ========================================================================== */

export function DiagnosisAndLabBoard({ filters }: { filters: GlobalFilters }) {
  const [diag, setDiag] = useState<Record<string, unknown> | null>(null);
  const [dims, setDims] = useState<{
    dimensions: { key: string; label: string }[];
    metrics: { key: string; label: string }[];
  } | null>(null);
  const [selDim, setSelDim] = useState("model");
  const [selMetric, setSelMetric] = useState("tcer");
  const [cmp, setCmp] = useState<Record<string, unknown> | null>(null);
  const [recs, setRecs] = useState<Record<string, unknown>[]>([]);

  useEffect(() => {
    serverApi.diagnosis(filters).then(setDiag).catch(() => {});
    serverApi
      .dimensions()
      .then((d) => {
        const typed = d as {
          dimensions: { key: string; label: string }[];
          metrics: { key: string; label: string }[];
        };
        setDims(typed);
        if (
          typed.metrics &&
          typed.metrics.length > 0 &&
          !typed.metrics.some((m) => m.key === selMetric)
        ) {
          setSelMetric(typed.metrics[0].key);
        }
      })
      .catch(() => {});
    serverApi
      .insights(filters)
      .then((res) =>
        setRecs((res.recommendations as Record<string, unknown>[]) || []),
      )
      .catch(() => {});
  }, [filters]);

  useEffect(() => {
    serverApi
      .compare(filters, selDim, selMetric)
      .then(setCmp)
      .catch(() => {});
  }, [filters, selDim, selMetric]);

  const domains = (diag?.domains as Record<string, unknown>[]) || [];
  const cohorts = (cmp?.cohorts as Record<string, unknown>[]) || [];

  // Compute CI domain across cohorts for visual whisker bars
  const ciExtent = useMemo(() => {
    let lo = 0;
    let hi = 0;
    for (const c of cohorts) {
      if (c.ci_low !== null && c.ci_low !== undefined) {
        lo = Math.min(lo, Number(c.ci_low));
      }
      if (c.ci_high !== null && c.ci_high !== undefined) {
        hi = Math.max(hi, Number(c.ci_high));
      }
    }
    const maxAbs = Math.max(Math.abs(lo), Math.abs(hi), 1);
    return { min: -maxAbs * 1.1, max: maxAbs * 1.1 };
  }, [cohorts]);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      {/* 6-Domain Manager Diagnosis */}
      <div className="card">
        <div className="card-header">
          <h3 className="card-title">六域健康度自动诊断</h3>
          {diag?.caveat ? (
            <span style={{ fontSize: 11.5, color: "var(--fg-muted)" }}>
              {String(diag.caveat)}
            </span>
          ) : null}
        </div>
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(340px, 1fr))",
            gap: 10,
          }}
        >
          {domains.map((dom) => {
            const findings = (dom.findings as Record<string, unknown>[]) || [];
            return (
              <div
                key={String(dom.key)}
                style={{
                  padding: "11px 13px",
                  borderRadius: 8,
                  background: "var(--bg-1)",
                  border: "1px solid var(--border-subtle)",
                }}
              >
                <div style={{ fontWeight: 650, marginBottom: 6 }}>
                  {String(dom.label)}
                </div>
                {findings.map((f, i) => {
                  const sb = severityBadge(String(f.severity ?? "ok"));
                  return (
                    <div key={i} style={{ marginBottom: 6, fontSize: 12 }}>
                      <Badge tone={sb.tone}>{sb.label}</Badge>{" "}
                      <strong>{String(f.title ?? "")}</strong>
                      {f.detail ? (
                        <div
                          style={{ color: "var(--fg-secondary)", marginTop: 2 }}
                        >
                          {String(f.detail)}
                        </div>
                      ) : null}
                    </div>
                  );
                })}
              </div>
            );
          })}
        </div>
      </div>

      {/* Automated Recommendations */}
      {recs.length > 0 && (
        <div className="card">
          <div className="card-header">
            <h3 className="card-title">数据驱动配置建议</h3>
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            {recs.map((r, i) => (
              <div
                key={i}
                style={{
                  padding: "9px 12px",
                  borderRadius: 7,
                  background: "var(--bg-1)",
                  border: "1px solid var(--border-subtle)",
                  fontSize: 12.5,
                }}
              >
                <strong>{String(r.title ?? r.headline ?? "")}</strong>
                <div style={{ color: "var(--fg-secondary)", marginTop: 2 }}>
                  {String(r.detail ?? r.evidence ?? "")}
                </div>
              </div>
            ))}
          </div>
        </div>
      )}

      {/* Stratified Bootstrap Decision Lab */}
      <div className="card">
        <div className="card-header">
          <h3 className="card-title">
            分层对比分析（按任务类型与会话规模分层，1000 次重采样 95% 置信区间）
          </h3>
          <div style={{ display: "flex", gap: 8 }}>
            <select
              className="select"
              value={selDim}
              onChange={(e) => setSelDim(e.target.value)}
            >
              {(dims?.dimensions ?? []).map((d) => (
                <option key={d.key} value={d.key}>
                  维度：{d.label}
                </option>
              ))}
            </select>
            <select
              className="select"
              value={selMetric}
              onChange={(e) => setSelMetric(e.target.value)}
            >
              {(dims?.metrics ?? []).map((m) => (
                <option key={m.key} value={m.key}>
                  目标指标：{m.label}
                </option>
              ))}
            </select>
          </div>
        </div>

        {cmp?.caveat ? (
          <div
            style={{
              fontSize: 11.5,
              color: "var(--fg-muted)",
              marginBottom: 10,
            }}
          >
            {String(cmp.caveat)}
          </div>
        ) : null}

        {cohorts.length === 0 ? (
          <EmptyState title="当前筛选条件下样本不足以构成最小分层对照分组" />
        ) : (
          <div className="data-table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>分组 ({String(cmp?.dimension_label ?? selDim)})</th>
                  <th className="num">样本数</th>
                  <th className="num">组内中位数</th>
                  <th className="num">其余对照中位数</th>
                  <th className="num">分层校正差异</th>
                  <th>95% 置信区间分布</th>
                  <th className="num">未分层原始差异</th>
                  <th>证据等级</th>
                </tr>
              </thead>
              <tbody>
                {cohorts.map((c, i) => {
                  const stats = (c.stats as Record<string, unknown>) || {};
                  const cStats =
                    (c.contrast_stats as Record<string, unknown>) || {};
                  const grade = String(c.grade ?? "insufficient");
                  const hasCi =
                    c.ci_low !== null &&
                    c.ci_low !== undefined &&
                    c.ci_high !== null &&
                    c.ci_high !== undefined;
                  const span = ciExtent.max - ciExtent.min || 1;
                  const pctPos = (v: number) =>
                    Math.max(0, Math.min(100, ((v - ciExtent.min) / span) * 100));
                  const loPct = hasCi ? pctPos(Number(c.ci_low)) : 50;
                  const hiPct = hasCi ? pctPos(Number(c.ci_high)) : 50;
                  const midPct =
                    c.diff !== null && c.diff !== undefined
                      ? pctPos(Number(c.diff))
                      : 50;
                  const barColor =
                    hasCi && Number(c.ci_low) > 0
                      ? "#22c55e"
                      : hasCi && Number(c.ci_high) < 0
                        ? "#ef4444"
                        : "#38bdf8";

                  return (
                    <tr key={i}>
                      <td style={{ fontWeight: 600 }}>{String(c.label)}</td>
                      <td className="num">{num(c.sessions, 0)}</td>
                      <td className="num">{num(stats.median, 2)}</td>
                      <td className="num">{num(cStats.median, 2)}</td>
                      <td
                        className="num"
                        style={{
                          fontWeight: 600,
                          color:
                            c.diff !== null && Number(c.diff) > 0
                              ? "#86efac"
                              : c.diff !== null && Number(c.diff) < 0
                                ? "#fca5a5"
                                : undefined,
                        }}
                      >
                        {c.diff !== null
                          ? `${Number(c.diff) > 0 ? "+" : ""}${num(c.diff, 2)}`
                          : "-"}
                      </td>
                      <td style={{ minWidth: 195 }}>
                        {hasCi ? (
                          <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
                            <div
                              style={{
                                position: "relative",
                                height: 10,
                                borderRadius: 5,
                                background: "rgba(255,255,255,0.05)",
                              }}
                            >
                              {/* Zero baseline */}
                              <div
                                style={{
                                  position: "absolute",
                                  left: "50%",
                                  top: 0,
                                  bottom: 0,
                                  width: 1,
                                  background: "rgba(255,255,255,0.22)",
                                }}
                              />
                              {/* CI Whisker */}
                              <div
                                style={{
                                  position: "absolute",
                                  left: `${loPct}%`,
                                  width: `${Math.max(2, hiPct - loPct)}%`,
                                  top: 3,
                                  height: 4,
                                  borderRadius: 2,
                                  background: barColor,
                                  opacity: 0.75,
                                }}
                              />
                              {/* Point Estimate */}
                              <div
                                style={{
                                  position: "absolute",
                                  left: `calc(${midPct}% - 3px)`,
                                  top: 2,
                                  width: 6,
                                  height: 6,
                                  borderRadius: "50%",
                                  background: "#f3f4f6",
                                }}
                              />
                            </div>
                            <span
                              className="tcer-num"
                              style={{ fontSize: 10.5, color: "var(--fg-secondary)" }}
                            >
                              [{num(c.ci_low, 2)}, {num(c.ci_high, 2)}]
                            </span>
                          </div>
                        ) : (
                          "-"
                        )}
                      </td>
                      <td className="num">{num(c.naive_diff, 2)}</td>
                      <td>
                        <Badge
                          tone={
                            grade === "strong"
                              ? "success"
                              : grade === "moderate"
                                ? "native"
                                : "neutral"
                          }
                        >
                          {String(c.grade_label ?? grade)}
                        </Badge>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  );
}

/* ==========================================================================
   5. 会话明细 (Sessions List, Visibility Control & Conversation Drawer)
   ========================================================================== */

export function SessionsBoard({ filters }: { filters: GlobalFilters }) {
  const [rows, setRows] = useState<Record<string, unknown>[]>([]);
  const [total, setTotal] = useState(0);
  const [detail, setDetail] = useState<Record<string, unknown> | null>(null);
  const [loading, setLoading] = useState(false);

  const load = () => {
    setLoading(true);
    serverApi
      .sessions(filters)
      .then((res) => {
        setRows(res.sessions || []);
        setTotal(res.total || 0);
      })
      .catch(() => {})
      .finally(() => setLoading(false));
  };

  useEffect(() => {
    load();
  }, [filters]);

  const toggleVis = async (id: number, current: string) => {
    const next = current === "public" ? "private" : "public";
    await serverApi.setVisibility({ id, visibility: next });
    load();
  };

  const detailRaw =
    detail && typeof detail.raw === "object" && detail.raw !== null
      ? (detail.raw as Record<string, unknown>)
      : detail;
  const detailConversation = (detailRaw?.conversation ??
    detail?.conversation ??
    []) as Record<string, unknown>[];

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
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
          <strong>已上传会话明细 ({total})</strong>
          <span
            style={{
              marginLeft: 10,
              fontSize: 12,
              color: "var(--fg-secondary)",
            }}
          >
            默认上传为私有（仅上传者本人可打开对话详情），本人可随时切换公开/私有；兼容展示历史上传记录。
          </span>
        </div>
        <button type="button" className="btn btn-sm" onClick={load}>
          {loading ? "刷新中…" : "刷新"}
        </button>
      </div>

      <div className="data-table-wrap">
        <table className="data-table">
          <thead>
            <tr>
              <th>时间</th>
              <th>来源</th>
              <th>项目</th>
              <th>成员</th>
              <th>会话标题</th>
              <th className="num">净增行</th>
              <th className="num">成本</th>
              <th className="num">TCER</th>
              <th>可见性</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((r) => {
              const id = Number(r.id);
              const vis = String(r.visibility ?? "private");
              const canView = Boolean(
                r.can_view || r.is_owner || vis === "public",
              );
              const isOwner = Boolean(r.is_owner);
              const tsRaw = Number(r.ts ?? r.started_at ?? r.uploaded_at ?? 0);
              const tsMs = tsRaw > 1e11 ? tsRaw : tsRaw * 1000;
              return (
                <tr key={id}>
                  <td className="tcer-num" style={{ fontSize: 11.5, whiteSpace: "nowrap" }}>
                    {tsRaw > 0
                      ? new Date(tsMs).toLocaleString("zh-CN", {
                          month: "2-digit",
                          day: "2-digit",
                          hour: "2-digit",
                          minute: "2-digit",
                        })
                      : "-"}
                  </td>
                  <td>
                    <SourceBadge source={String(r.source || "claude")} />
                  </td>
                  <td style={{ fontWeight: 600 }}>{String(r.project ?? "-")}</td>
                  <td>{String(r.person_display ?? r.person ?? "-")}</td>
                  <td style={{ maxWidth: 260 }}>
                    {String(r.title ?? r.session_id ?? "-")}
                  </td>
                  <td className="num">{num(r.net_loc, 0)}</td>
                  <td className="num" style={{ color: "var(--metric-cost)" }}>
                    {money(r.cost_usd)}
                  </td>
                  <td className="num">{num(r.tcer, 2)}</td>
                  <td>
                    <Badge tone={vis === "public" ? "success" : "neutral"}>
                      {vis === "public" ? "团队公开" : "本人私有"}
                    </Badge>
                  </td>
                  <td>
                    <div style={{ display: "flex", gap: 6 }}>
                      {canView && (
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={async () => {
                            const d = await serverApi.sessionDetail(id);
                            setDetail(d);
                          }}
                        >
                          查看详情
                        </button>
                      )}
                      {isOwner && (
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={() => toggleVis(id, vis)}
                        >
                          设为{vis === "public" ? "私有" : "公开"}
                        </button>
                      )}
                    </div>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>

      <Drawer
        open={detail !== null}
        title={String(
          detail?.title ??
            detailRaw?.title ??
            detail?.session_id ??
            "会话详情",
        )}
        onClose={() => setDetail(null)}
      >
        {detail && (
          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div className="kpi-grid">
              <KpiCard
                label="项目"
                value={String(detail.project ?? detailRaw?.project ?? "-")}
              />
              <KpiCard
                label="计费成本"
                value={money(detail.cost_usd ?? detailRaw?.cost_usd)}
              />
              <KpiCard
                label="净增行数"
                value={num(detail.net_loc ?? detailRaw?.net_loc, 0)}
              />
              <KpiCard
                label="TCER"
                value={num(detail.tcer ?? detailRaw?.tcer, 2)}
              />
            </div>

            {Array.isArray(detailConversation) &&
            detailConversation.length > 0 ? (
              <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                {detailConversation.map((msg, idx) => {
                  const textBody = String(msg.text ?? msg.content ?? "").trim();
                  const isToolUse =
                    !textBody &&
                    (msg.type === "tool_use" || Boolean(msg.name));
                  const toolTarget =
                    msg.input && typeof msg.input === "object"
                      ? String(
                          (msg.input as Record<string, unknown>).file_path ??
                            (msg.input as Record<string, unknown>).path ??
                            "",
                        )
                      : "";
                  return (
                    <div
                      key={idx}
                      className="card"
                      style={{
                        padding: isToolUse ? "8px 12px" : undefined,
                        borderColor:
                          msg.role === "user"
                            ? "rgba(59, 130, 246, 0.35)"
                            : "var(--border-subtle)",
                      }}
                    >
                      {isToolUse ? (
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 8,
                            fontSize: 12,
                            color: "var(--fg-secondary)",
                          }}
                        >
                          <Badge tone="neutral">工具调用</Badge>
                          <strong className="tcer-mono">
                            {String(msg.name ?? "Tool")}
                          </strong>
                          {toolTarget && (
                            <span className="tcer-mono">{toolTarget}</span>
                          )}
                        </div>
                      ) : (
                        <>
                          <div
                            style={{
                              fontSize: 11.5,
                              fontWeight: 600,
                              marginBottom: 4,
                              color:
                                msg.role === "user"
                                  ? "#93c5fd"
                                  : "var(--fg-secondary)",
                            }}
                          >
                            {msg.role === "user" ? "用户提问" : "AI 回复"}
                          </div>
                          <MarkdownBlock text={textBody} />
                        </>
                      )}
                    </div>
                  );
                })}
              </div>
            ) : (
              <EmptyState title="该上传记录未附带对话正文" />
            )}
          </div>
        )}
      </Drawer>
    </div>
  );
}

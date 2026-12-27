import React, { useEffect, useMemo, useRef, useState } from "react";
import { ArrowRight, Filter, Info, Search } from "lucide-react";
import {
  Badge,
  BubbleScatterChart,
  Drawer,
  EmptyState,
  KpiCard,
  MarkdownBlock,
  MiniSparkline,
  MultiSeriesLineChart,
  PulseOutlierStrip,
  SourceBadge,
  SourceIcon,
  TurnTimelineChart,
  VendorIcon,
  compactTelemetryNum,
  notifyToast,
  shortenModelId,
  type LineSeriesPoint,
  type PercentileOverlay,
  type PulseBucketItem,
  type TurnStat,
} from "@tcer/ui";
import { localizeServerError, serverApi, type GlobalFilters } from "../api";

function srvErrText(err: unknown): string {
  return localizeServerError(
    err instanceof Error ? err.message : String(err),
  );
}

/* ==========================================================================
   Shared Telemetry Formatters & Brand Badges
   ========================================================================== */

function num(v: unknown, digits = 2): string {
  if (v === null || v === undefined || v === "" || Number.isNaN(Number(v))) {
    return "-";
  }
  const n = Number(v);
  if (!Number.isFinite(n)) return "-";
  if (digits === 0) return Math.round(n).toLocaleString("en-US");
  return n.toFixed(digits);
}

function pct(v: unknown, digits = 1): string {
  if (v === null || v === undefined || v === "" || Number.isNaN(Number(v))) {
    return "-";
  }
  const n = Number(v);
  if (!Number.isFinite(n)) return "-";
  return `${(n * 100).toFixed(digits)}%`;
}

function signedPct(v: unknown, digits = 0): string {
  if (v === null || v === undefined || v === "" || Number.isNaN(Number(v))) {
    return "-";
  }
  const n = Number(v);
  if (!Number.isFinite(n)) return "-";
  const p = n * 100;
  return `${p > 0 ? "+" : ""}${p.toFixed(digits)}%`;
}

function money(v: unknown, digits = 2): string {
  if (v === null || v === undefined || v === "" || Number.isNaN(Number(v))) {
    return "-";
  }
  const n = Number(v);
  if (!Number.isFinite(n)) return "-";
  if (Math.abs(n) > 0 && Math.abs(n) < 0.01 && digits === 2) {
    return `${n < 0 ? "-" : ""}$${Math.abs(n).toFixed(4)}`;
  }
  return `${n < 0 ? "-" : ""}$${Math.abs(n).toFixed(digits)}`;
}

function fmtLabVal(v: unknown, fmt: string): string {
  if (v === null || v === undefined || v === "" || Number.isNaN(Number(v))) {
    return "-";
  }
  const n = Number(v);
  if (!Number.isFinite(n)) return "-";
  switch (fmt) {
    case "pct":
      return `${(n * 100).toFixed(1)}%`;
    case "money":
      return money(n, 2);
    case "int":
      return Math.round(n).toLocaleString("en-US");
    case "float1":
      return n.toFixed(1);
    default:
      return n.toFixed(2);
  }
}

function fmtSignedLabVal(v: unknown, fmt: string): string {
  if (v === null || v === undefined || v === "" || Number.isNaN(Number(v))) {
    return "-";
  }
  const n = Number(v);
  if (!Number.isFinite(n)) return "-";
  const prefix = n > 0 ? "+" : "";
  return `${prefix}${fmtLabVal(n, fmt)}`;
}

function fmtDayLabel(d: Record<string, unknown>): string {
  if (d.day || d.date) return String(d.day ?? d.date);
  const ts = Number(d.ts ?? 0);
  if (ts > 0) {
    const ms = ts > 1e11 ? ts : ts * 1000;
    const dt = new Date(ms);
    const mm = String(dt.getMonth() + 1).padStart(2, "0");
    const dd = String(dt.getDate()).padStart(2, "0");
    return `${mm}-${dd}`;
  }
  return "-";
}

function calcSeriesQuantiles(vals: number[]): PercentileOverlay | null {
  const clean = vals.filter((v) => Number.isFinite(v)).sort((a, b) => a - b);
  if (clean.length < 2) return null;
  const q = (p: number) => {
    const pos = p * (clean.length - 1);
    const lo = Math.floor(pos);
    const hi = Math.ceil(pos);
    return lo === hi
      ? clean[lo]
      : clean[lo] * (1 - (pos - lo)) + clean[hi] * (pos - lo);
  };
  return { p25: q(0.25), p50: q(0.5), p75: q(0.75), p90: q(0.9) };
}

function severityBadge(sev: string): {
  label: string;
  tone: "danger" | "warn" | "native" | "success";
  rail: string;
} {
  switch (sev) {
    case "high":
      return { label: "告警", tone: "danger", rail: "srv-rail-danger" };
    case "medium":
      return { label: "预警", tone: "warn", rail: "srv-rail-warn" };
    case "low":
      return { label: "关注", tone: "native", rail: "srv-rail-info" };
    default:
      return { label: "健康", tone: "success", rail: "srv-rail-ok" };
  }
}

function weakSpotMeta(kind: string): {
  label: string;
  entityKind: "person" | "project";
} {
  switch (kind) {
    case "person_churn":
      return { label: "成员高返工率", entityKind: "person" };
    case "person_error":
      return { label: "成员高工具错误率", entityKind: "person" };
    case "project_churn":
      return { label: "项目高返工率", entityKind: "project" };
    case "project_error":
      return { label: "项目高工具错误率", entityKind: "project" };
    case "high_churn":
    case "churn_ratio":
      return { label: "高返工率", entityKind: "project" };
    case "tool_error":
    case "tool_error_rate":
      return { label: "高工具错误率", entityKind: "project" };
    case "low_rbw":
    case "read_before_write":
      return { label: "先读后写偏低", entityKind: "project" };
    default:
      return { label: "质量偏离", entityKind: "project" };
  }
}

const LEGACY_SOURCE_META: Record<
  string,
  { label: string; asset?: string; vendorModel?: string }
> = {
  workbuddy: { label: "WorkBuddy", asset: "/assets/workbuddy.png" },
  codebuddy: { label: "WorkBuddy", asset: "/assets/workbuddy.png" },
  grok: { label: "Grok", asset: "/assets/grok.png", vendorModel: "grok" },
  devin: { label: "Devin", vendorModel: "devin" },
};

export function ServerSourceChip({ source }: { source: string }) {
  const s = (source || "claude").toLowerCase().trim();
  const legacy = LEGACY_SOURCE_META[s];
  if (legacy) {
    return (
      <Badge tone="neutral" title={`${legacy.label}（历史兼容上传）`}>
        {legacy.asset ? (
          <img
            src={legacy.asset}
            alt={legacy.label}
            width={13}
            height={13}
            className="brand-icon"
            style={{ width: 13, height: 13 }}
          />
        ) : (
          <VendorIcon model={legacy.vendorModel || s} size={13} />
        )}
        <span>{legacy.label}</span>
      </Badge>
    );
  }
  return <SourceBadge source={s} />;
}

function ServerModelCell({
  display,
  rawModel,
  compact = false,
}: {
  display?: unknown;
  rawModel?: unknown;
  compact?: boolean;
}) {
  const rawStr = String(rawModel ?? "").trim();
  const dispStr = String(display ?? "").trim();
  const effective = dispStr || rawStr;
  if (!effective || effective === "-" || effective === "未标注") {
    return <span style={{ color: "var(--fg-muted)" }}>未标注</span>;
  }
  const text = compact ? shortenModelId(rawStr || dispStr) || effective : effective;
  return (
    <span
      className="srv-model-cell"
      title={rawStr && rawStr !== dispStr ? `${dispStr} (${rawStr})` : effective}
    >
      <VendorIcon model={rawStr || dispStr} size={15} />
      <span>{text}</span>
    </span>
  );
}

function ShareNumCell({
  text,
  ratio,
  color = "#3b82f6",
  className = "",
}: {
  text: string;
  ratio: number;
  color?: string;
  className?: string;
}) {
  const pctW = Math.max(0, Math.min(100, (Number.isFinite(ratio) ? ratio : 0) * 100));
  return (
    <div className="srv-share-cell">
      <span className={`tcer-num ${className}`.trim()}>{text}</span>
      <div className="srv-share-track">
        <div
          className="srv-share-fill"
          style={{
            width: `${pctW > 0 ? Math.max(3, pctW) : 0}%`,
            background: color,
          }}
        />
      </div>
    </div>
  );
}

function HeroKpiTile({
  label,
  value,
  valClass = "metric-val-basic",
  relDelta,
  higherIsBetter = true,
  footLeft,
  footRight,
  sparkValues,
  sparkColor = "#3b82f6",
  tip,
}: {
  label: string;
  value: string;
  valClass?: string;
  relDelta?: unknown;
  higherIsBetter?: boolean;
  footLeft?: string;
  footRight?: string;
  sparkValues?: number[];
  sparkColor?: string;
  tip?: string;
}) {
  const hasRel =
    relDelta !== null &&
    relDelta !== undefined &&
    !Number.isNaN(Number(relDelta)) &&
    Number.isFinite(Number(relDelta));
  const relNum = hasRel ? Number(relDelta) : 0;
  const deltaTone = !hasRel
    ? ""
    : Math.abs(relNum) < 0.005
      ? "srv-delta-neutral"
      : (higherIsBetter && relNum > 0) || (!higherIsBetter && relNum < 0)
        ? "srv-delta-good"
        : "srv-delta-warn";

  return (
    <div className="srv-hero-tile" title={tip}>
      <div className="srv-hero-top">
        <span>{label}</span>
        {hasRel && (
          <span className={`srv-delta-pill ${deltaTone}`}>
            环比 {signedPct(relNum, 0)}
          </span>
        )}
      </div>
      <div className="srv-hero-mid">
        <div className={`srv-hero-val ${valClass}`}>{value}</div>
        {sparkValues && sparkValues.length >= 2 && (
          <MiniSparkline values={sparkValues} color={sparkColor} />
        )}
      </div>
      {(footLeft || footRight) && (
        <div className="srv-hero-foot">
          <span>{footLeft || ""}</span>
          {footRight && <span>{footRight}</span>}
        </div>
      )}
    </div>
  );
}

/* ==========================================================================
   1. 项目总览 (Projects ROI, Penetration & Group Summary Drawer)
   ========================================================================== */

type ProjectSortKey =
  | "sessions"
  | "penetration"
  | "net_loc"
  | "cost_usd"
  | "tcer"
  | "churn_ratio"
  | "roi";

export function ProjectsBoard({
  filters,
  onApplyFilter,
}: {
  filters: GlobalFilters;
  onApplyFilter?: (patch: Partial<GlobalFilters>) => void;
}) {
  const [data, setData] = useState<Record<string, unknown> | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [sortKey, setSortKey] = useState<ProjectSortKey>("roi");
  const [sortDesc, setSortDesc] = useState(true);
  const [inspectProject, setInspectProject] = useState<string | null>(null);
  const [groupSummary, setGroupSummary] = useState<Record<
    string,
    unknown
  > | null>(null);
  const [visMsg, setVisMsg] = useState<string | null>(null);
  const reqSeqRef = useRef(0);
  const drawerSeqRef = useRef(0);

  const load = () => {
    const reqId = ++reqSeqRef.current;
    setLoading(true);
    setError(null);
    serverApi
      .projects(filters)
      .then((res) => {
        if (reqId === reqSeqRef.current) setData(res);
      })
      .catch((err) => {
        if (reqId === reqSeqRef.current) setError(srvErrText(err));
      })
      .finally(() => {
        if (reqId === reqSeqRef.current) setLoading(false);
      });
  };

  useEffect(() => {
    load();
  }, [filters]);

  const openProjectDrawer = async (projName: string) => {
    const dReq = ++drawerSeqRef.current;
    setInspectProject(projName);
    setGroupSummary(null);
    setVisMsg(null);
    try {
      const gs = await serverApi.groupSummary(filters, projName);
      if (dReq === drawerSeqRef.current) {
        setGroupSummary(gs);
      }
    } catch (err) {
      if (dReq === drawerSeqRef.current) {
        setGroupSummary(null);
        notifyToast(srvErrText(err), "warn");
      }
    }
  };

  const projects = (data?.projects as Record<string, unknown>[]) || [];

  const sortedProjects = useMemo(() => {
    const arr = [...projects];
    arr.sort((a, b) => {
      const av =
        a[sortKey] !== null && a[sortKey] !== undefined
          ? Number(a[sortKey])
          : -Infinity;
      const bv =
        b[sortKey] !== null && b[sortKey] !== undefined
          ? Number(b[sortKey])
          : -Infinity;
      return sortDesc ? bv - av : av - bv;
    });
    return arr;
  }, [projects, sortKey, sortDesc]);

  const maxCost = useMemo(
    () =>
      Math.max(
        1e-9,
        ...projects.map((p) => Math.max(0, Number(p.cost_usd ?? 0))),
      ),
    [projects],
  );
  const maxLoc = useMemo(
    () =>
      Math.max(
        1,
        ...projects.map((p) => Math.max(0, Number(p.net_loc ?? 0))),
      ),
    [projects],
  );

  if (error && !data) {
    return (
      <EmptyState
        title="项目总览看板加载失败"
        description={error}
        action={
          <button type="button" className="btn btn-sm btn-primary" onClick={load}>
            重新加载
          </button>
        }
      />
    );
  }

  if (loading && !data) {
    return <div className="card">正在加载项目投入产出与渗透率看板…</div>;
  }

  const kpis = (data?.kpis as Record<string, unknown>) || {};
  const outliers = (data?.outliers as Record<string, unknown>[]) || [];
  const baselineTcer = Number(data?.baseline_tcer ?? 26.22);

  const toggleSort = (k: ProjectSortKey) => {
    if (sortKey === k) setSortDesc((d) => !d);
    else {
      setSortKey(k);
      setSortDesc(true);
    }
  };
  const sortArrow = (k: ProjectSortKey) =>
    sortKey === k ? (sortDesc ? " ▾" : " ▴") : "";

  return (
    <div className="srv-stack">
      <div className="srv-hero-grid">
        <HeroKpiTile
          label="活跃工程项目"
          value={num(kpis.total_projects ?? 0, 0)}
          footLeft={`本周期新活跃 ${num(kpis.new_active ?? 0, 0)} 个`}
          tip="当前时间与成员筛选范围内存在有效会话或聚合记录的项目总数"
        />
        <HeroKpiTile
          label="平均先读后写渗透率"
          value={pct(kpis.mean_penetration)}
          relDelta={kpis.penetration_mom}
          higherIsBetter
          footLeft="各项目编辑前先读取上下文比例均值"
          tip="衡量团队利用 AI 先探索理解代码再动手的渗透深度（越高代表盲改越少）"
        />
        <HeroKpiTile
          label="综合效率回报倍数"
          value={
            kpis.blended_roi !== null && kpis.blended_roi !== undefined
              ? `${num(kpis.blended_roi, 1)}x`
              : "-"
          }
          valClass="metric-val-compound"
          footLeft={`基准 TCER ${num(baselineTcer, 2)} 行/百万Token`}
          tip={`含基准参数参考值：各项目聚合 TCER 相对基准线 (${num(baselineTcer, 2)}) 的平均回报倍数`}
        />
        <HeroKpiTile
          label="项目间效率离散度"
          value={
            kpis.efficiency_variance !== null &&
            kpis.efficiency_variance !== undefined
              ? `${num(kpis.efficiency_variance, 0)}%`
              : "-"
          }
          footLeft="变异系数 (标准差 / 均值)"
          tip="离散度越高说明不同仓库之间的上下文规则与工具配置成熟度差距越大"
        />
      </div>

      {outliers.length > 0 && (
        <div className="card">
          <div className="card-header">
            <h3 className="card-title">显著偏离均值项目 (|z| ≥ 1.5σ)</h3>
            <span className="srv-info-hint" title="点击项目名称可一键过滤全局看板">
              <Filter size={11} />
              点击项目可切片下钻
            </span>
          </div>
          <div className="srv-grid-3">
            {outliers.map((o, i) => {
              const projName = String(o.project ?? "");
              const over = Boolean(o.over);
              return (
                <div
                  key={i}
                  className={`srv-rail-card ${
                    over ? "srv-rail-ok" : "srv-rail-warn"
                  }`}
                >
                  <div
                    style={{
                      display: "flex",
                      justifyContent: "space-between",
                      alignItems: "center",
                      gap: 8,
                    }}
                  >
                    <button
                      type="button"
                      className="srv-entity-btn"
                      onClick={() => onApplyFilter?.({ projects: [projName] })}
                    >
                      {projName}
                    </button>
                    <Badge tone={over ? "success" : "warn"}>
                      z = {num(o.z, 2)}
                    </Badge>
                  </div>
                  <div
                    className="tcer-num"
                    style={{ fontSize: 12, color: "var(--fg-secondary)" }}
                  >
                    回报倍数 {num(o.roi, 1)}x
                    {o.reason ? `，${String(o.reason)}` : ""}
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      )}

      {projects.length > 0 ? (
        <>
          <BubbleScatterChart
            title="各项目先读后写渗透率 vs 效率回报倍数（点击气泡查看项目汇总）"
            xLabel="先读后写渗透率 (%)"
            yLabel="效率回报倍数"
            points={projects
              .filter((p) => p.penetration !== null && p.roi !== null)
              .map((p) => ({
                x: Number(p.penetration ?? 0) * 100,
                y: Number(p.roi ?? 0),
                tokens: Number(p.total_tokens ?? 0) || undefined,
                size: Math.max(
                  6,
                  Math.min(18, Math.sqrt(Number(p.sessions ?? 1)) * 2.5),
                ),
                label: String(p.project ?? "-"),
              }))}
            onSelectPoint={(ptIdx) => {
              const valid = projects.filter(
                (p) => p.penetration !== null && p.roi !== null,
              );
              const hit = valid[ptIdx];
              if (hit && hit.project) {
                openProjectDrawer(String(hit.project));
              }
            }}
          />

          <div className="data-table-wrap">
            <div className="srv-table-headbar">
              <span className="srv-table-title tcer-num">
                项目效能与回报全景矩阵 ({projects.length})
              </span>
              <span
                className="srv-info-hint"
                title="点击项目名打开可见性与汇总抽屉；点击表头按指标排序；琥珀色数值含基准参考参数"
              >
                <Info size={11} />
                点击项目查看汇总与可见性控制
              </span>
            </div>
            <table className="data-table">
              <thead>
                <tr>
                  <th>项目名称</th>
                  <th>主力模型</th>
                  <th
                    className="num srv-th-sort"
                    onClick={() => toggleSort("sessions")}
                  >
                    会话数{sortArrow("sessions")}
                  </th>
                  <th
                    className="num srv-th-sort"
                    onClick={() => toggleSort("penetration")}
                  >
                    先读后写{sortArrow("penetration")}
                  </th>
                  <th
                    className="num srv-th-sort"
                    onClick={() => toggleSort("net_loc")}
                  >
                    净增代码行{sortArrow("net_loc")}
                  </th>
                  <th
                    className="num srv-th-sort"
                    onClick={() => toggleSort("cost_usd")}
                  >
                    计费成本{sortArrow("cost_usd")}
                  </th>
                  <th
                    className="num srv-th-sort"
                    onClick={() => toggleSort("tcer")}
                  >
                    TCER{sortArrow("tcer")}
                  </th>
                  <th
                    className="num srv-th-sort"
                    onClick={() => toggleSort("churn_ratio")}
                  >
                    返工率{sortArrow("churn_ratio")}
                  </th>
                  <th
                    className="num"
                    title="参考估算：净增行 / 18 行每小时基准 - AI 会话墙钟小时"
                  >
                    估算省时
                  </th>
                  <th
                    className="num srv-th-sort"
                    title="参考倍数：项目聚合 TCER / 基准 TCER"
                    onClick={() => toggleSort("roi")}
                  >
                    回报倍数{sortArrow("roi")}
                  </th>
                  <th>操作</th>
                </tr>
              </thead>
              <tbody>
                {sortedProjects.map((p, i) => {
                  const pName = String(p.project ?? "-");
                  const costVal = Number(p.cost_usd ?? 0);
                  const locVal = Number(p.net_loc ?? 0);
                  return (
                    <tr key={i}>
                      <td>
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 8,
                          }}
                        >
                          <button
                            type="button"
                            className="srv-entity-btn"
                            onClick={() => openProjectDrawer(pName)}
                          >
                            {pName}
                          </button>
                          {Boolean(p.stack) && (
                            <Badge tone="neutral">{String(p.stack)}</Badge>
                          )}
                        </div>
                      </td>
                      <td>
                        <ServerModelCell
                          display={p.primary_model}
                          rawModel={p.primary_raw_model}
                        />
                      </td>
                      <td className="num">{num(p.sessions, 0)}</td>
                      <td className="num">{pct(p.penetration)}</td>
                      <td className="num">
                        <ShareNumCell
                          text={num(p.net_loc, 0)}
                          ratio={Math.max(0, locVal) / maxLoc}
                          color="#3b82f6"
                        />
                      </td>
                      <td className="num">
                        <ShareNumCell
                          text={money(p.cost_usd)}
                          ratio={Math.max(0, costVal) / maxCost}
                          color="#f59e0b"
                          className="metric-val-cost"
                        />
                      </td>
                      <td className="num metric-val-compound">
                        {num(p.tcer, 2)}
                      </td>
                      <td className="num">{pct(p.churn_ratio)}</td>
                      <td className="num metric-val-compound">
                        {p.hours_saved !== null && p.hours_saved !== undefined
                          ? `${num(p.hours_saved, 0)} h`
                          : "-"}
                      </td>
                      <td className="num metric-val-compound">
                        {p.roi !== null && p.roi !== undefined
                          ? `${num(p.roi, 1)}x`
                          : "-"}
                      </td>
                      <td>
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() =>
                            onApplyFilter?.({ projects: [pName] })
                          }
                        >
                          筛选此项
                        </button>
                      </td>
                    </tr>
                  );
                })}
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

      <Drawer
        open={inspectProject !== null}
        title={`项目汇总与可见性：${inspectProject ?? ""}`}
        onClose={() => setInspectProject(null)}
      >
        {inspectProject && (
          <div className="srv-stack">
            <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
              <button
                type="button"
                className="btn btn-sm btn-primary"
                onClick={() => {
                  onApplyFilter?.({ projects: [inspectProject] });
                  setInspectProject(null);
                }}
              >
                <Filter size={12} />
                按「{inspectProject}」筛选全站看板
              </button>
            </div>

            {groupSummary ? (
              <>
                <div className="kpi-grid">
                  <KpiCard
                    label="对您可见会话数"
                    value={num(groupSummary.sessions, 0)}
                    sub="含公开会话与您本人私有上传"
                  />
                  <KpiCard
                    label="可见计费成本"
                    value={money(groupSummary.cost_usd)}
                  />
                  <KpiCard
                    label="可见净增代码行"
                    value={num(groupSummary.net_loc, 0)}
                  />
                  <KpiCard
                    label="聚合 TCER"
                    value={num(groupSummary.tcer, 2)}
                    compound
                  />
                  <KpiCard
                    label="缓存命中率"
                    value={pct(groupSummary.chr)}
                  />
                  <KpiCard
                    label="自返工率"
                    value={pct(groupSummary.churn_ratio)}
                  />
                </div>

                <div className="card">
                  <div className="card-header">
                    <h3 className="card-title">
                      您在该项目上传的会话可见性批量管理
                    </h3>
                  </div>
                  <div
                    className="tcer-num"
                    style={{
                      fontSize: 12.5,
                      color: "var(--fg-secondary)",
                      marginBottom: 10,
                    }}
                  >
                    您本人共上传 {num(groupSummary.owned_count, 0)} 条记录（当前团队公开{" "}
                    {num(groupSummary.owned_public, 0)} 条，本人私有{" "}
                    {num(groupSummary.owned_private, 0)} 条）。
                  </div>
                  {Number(groupSummary.owned_count ?? 0) > 0 && (
                    <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                      <button
                        type="button"
                        className="btn btn-sm btn-primary"
                        onClick={async () => {
                          try {
                            const res = await serverApi.setVisibility({
                              project: inspectProject,
                              visibility: "public",
                            });
                            setVisMsg(
                              `已将您在该项目的 ${res.updated ?? 0} 条最新记录设为团队公开`,
                            );
                            openProjectDrawer(inspectProject);
                          } catch (err) {
                            notifyToast(srvErrText(err), "warn");
                          }
                        }}
                      >
                        本人记录全部设为团队公开
                      </button>
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={async () => {
                          try {
                            const res = await serverApi.setVisibility({
                              project: inspectProject,
                              visibility: "private",
                            });
                            setVisMsg(
                              `已将您在该项目的 ${res.updated ?? 0} 条记录恢复为本人私有`,
                            );
                            openProjectDrawer(inspectProject);
                          } catch (err) {
                            notifyToast(srvErrText(err), "warn");
                          }
                        }}
                      >
                        本人记录全部设为本人私有
                      </button>
                    </div>
                  )}
                  {visMsg && (
                    <div
                      style={{
                        marginTop: 8,
                        fontSize: 12,
                        color: "#86efac",
                      }}
                    >
                      {visMsg}
                    </div>
                  )}
                </div>
              </>
            ) : (
              <div className="card">正在加载该项目可见范围汇总…</div>
            )}
          </div>
        )}
      </Drawer>
    </div>
  );
}

/* ==========================================================================
   2. 投入产出 (Executive Spend, Langfuse Pulse, Linear Percentiles & Helicone Cache ROI)
   ========================================================================== */

type ExecPulseMode = "cost" | "loc" | "sessions" | "tokens";
type ExecChartMode = "dual" | "cost" | "loc" | "cpe" | "tcer";

export function ExecBoard({
  filters,
  onApplyFilter,
}: {
  filters: GlobalFilters;
  onApplyFilter?: (patch: Partial<GlobalFilters>) => void;
}) {
  const [data, setData] = useState<Record<string, unknown> | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [reloadTick, setReloadTick] = useState(0);
  const [pulseMode, setPulseMode] = useState<ExecPulseMode>("cost");
  const [pulseRange, setPulseRange] = useState<[number, number] | null>(null);
  const [chartMode, setChartMode] = useState<ExecChartMode>("dual");

  useEffect(() => {
    let cancelled = false;
    setPulseRange(null);
    setError(null);
    serverApi
      .exec(filters)
      .then((res) => {
        if (!cancelled) setData(res);
      })
      .catch((err) => {
        if (!cancelled) setError(srvErrText(err));
      });
    return () => {
      cancelled = true;
    };
  }, [filters, reloadTick]);

  const trend = (data?.trend as Record<string, unknown>[]) || [];
  const projects = (data?.projects as Record<string, unknown>[]) || [];

  const pulseBuckets: PulseBucketItem[] = useMemo(() => {
    return trend.map((d) => {
      const val =
        pulseMode === "cost"
          ? Number(d.cost_usd ?? 0)
          : pulseMode === "loc"
            ? Math.max(0, Number(d.net_loc ?? 0))
            : pulseMode === "sessions"
              ? Number(d.sessions ?? 0)
              : Number(d.total_tokens ?? 0);
      return {
        label: fmtDayLabel(d),
        value: val,
        count: Math.max(1, Number(d.sessions ?? 1)),
        detail: `${num(d.sessions ?? 0, 0)} 会话`,
      };
    });
  }, [trend, pulseMode]);

  const slicedTrend = useMemo(() => {
    if (!pulseRange) return trend;
    return trend.filter(
      (_, idx) => idx >= pulseRange[0] && idx <= pulseRange[1],
    );
  }, [trend, pulseRange]);

  const explorerConfig = useMemo(() => {
    if (chartMode === "dual") {
      const pts: LineSeriesPoint[] = slicedTrend.map((d) => ({
        xLabel: fmtDayLabel(d),
        title: `日期 ${fmtDayLabel(d)}`,
        subtitle: `${num(d.sessions ?? 0, 0)} 个会话  千行成本 ${money(d.cpe)}`,
        y1: Number(d.cost_usd ?? 0),
        y2: Number(d.net_loc ?? 0),
      }));
      return {
        points: pts,
        primary: {
          label: "每日计费成本",
          color: "#f59e0b",
          format: (v: number) => money(v, 2),
        },
        secondary: {
          label: "每日净增代码行",
          color: "#22c55e",
          unit: "行",
          format: (v: number) => compactTelemetryNum(Math.round(v)),
        },
        dualAxis: true,
        percentiles: null,
      };
    }

    const meta =
      chartMode === "cost"
        ? {
            key: "cost_usd",
            label: "每日计费成本",
            color: "#f59e0b",
            unit: undefined,
            fmt: (v: number) => money(v, 2),
          }
        : chartMode === "loc"
          ? {
              key: "net_loc",
              label: "每日净增代码行",
              color: "#22c55e",
              unit: "行",
              fmt: (v: number) => compactTelemetryNum(Math.round(v)),
            }
          : chartMode === "cpe"
            ? {
                key: "cpe",
                label: "每日千行代码成本",
                color: "#fb923c",
                unit: "$/千行",
                fmt: (v: number) => money(v, 2),
              }
            : {
                key: "tcer",
                label: "每日聚合 TCER",
                color: "#eab308",
                unit: "行/百万Token",
                fmt: (v: number) => compactTelemetryNum(Math.round(v)),
              };

    const valid = slicedTrend.filter(
      (d) => d[meta.key] !== null && d[meta.key] !== undefined,
    );
    const pts: LineSeriesPoint[] = valid.map((d) => ({
      xLabel: fmtDayLabel(d),
      title: `日期 ${fmtDayLabel(d)}`,
      subtitle: `${num(d.sessions ?? 0, 0)} 个会话  成本 ${money(d.cost_usd)}  净增 ${num(d.net_loc, 0)} 行`,
      y1: Number(d[meta.key] ?? 0),
    }));
    return {
      points: pts,
      primary: {
        label: meta.label,
        color: meta.color,
        unit: meta.unit,
        format: meta.fmt,
      },
      secondary: undefined,
      dualAxis: false,
      percentiles: calcSeriesQuantiles(pts.map((p) => p.y1)),
    };
  }, [slicedTrend, chartMode]);

  if (!data && error) {
    return (
      <EmptyState
        title="投入产出看板加载失败"
        description={error}
        action={
          <button
            type="button"
            className="btn btn-sm btn-primary"
            onClick={() => setReloadTick((t) => t + 1)}
          >
            重新加载
          </button>
        }
      />
    );
  }
  if (!data) return <div className="card">正在汇总团队投入产出…</div>;

  const kpis = (data.kpis as Record<string, Record<string, unknown>>) || {};
  const cache = (data.cache as Record<string, unknown>) || {};
  const dist =
    (data.distributions as Record<string, Record<string, unknown>>) || {};
  const coverage = (data.coverage as Record<string, unknown>) || {};

  const crTok = Math.max(0, Number(cache.cache_read_tokens ?? 0));
  const cwTok = Math.max(0, Number(cache.cache_write_tokens ?? 0));
  const inTok = Math.max(0, Number(cache.input_tokens ?? 0));
  const outTok = Math.max(0, Number(cache.output_tokens ?? 0));
  const sumSegTok = crTok + cwTok + inTok + outTok;

  const uncachedUsd =
    cache.uncached_cost_usd !== null && cache.uncached_cost_usd !== undefined
      ? Number(cache.uncached_cost_usd)
      : null;
  const actualUsd =
    cache.actual_cost_usd !== null && cache.actual_cost_usd !== undefined
      ? Number(cache.actual_cost_usd)
      : null;
  const savedUsd =
    cache.saved_usd !== null && cache.saved_usd !== undefined
      ? Number(cache.saved_usd)
      : null;
  const savingsPct =
    cache.savings_pct !== null && cache.savings_pct !== undefined
      ? Number(cache.savings_pct)
      : null;

  const maxProjLoc = Math.max(
    1,
    ...projects.map((p) => Math.max(0, Number(p.net_loc ?? 0))),
  );

  return (
    <div className="srv-stack">
      <div className="srv-hero-grid">
        <HeroKpiTile
          label="团队总成本"
          value={money(kpis.cost_usd?.value)}
          valClass="metric-val-cost"
          relDelta={kpis.cost_usd?.rel}
          higherIsBetter={false}
          sparkValues={trend.map((d) => Number(d.cost_usd ?? 0))}
          sparkColor="#f59e0b"
          footLeft={`上期 ${money(kpis.cost_usd?.prev)}`}
          footRight={
            dist.cost_usd?.p50 !== null && dist.cost_usd?.p50 !== undefined
              ? `单次 P50 ${money(dist.cost_usd.p50)}`
              : undefined
          }
          tip={`单会话成本分布：P50 ${money(dist.cost_usd?.p50)}，P90 ${money(dist.cost_usd?.p90)}`}
        />
        <HeroKpiTile
          label="净增代码产出"
          value={num(kpis.net_loc?.value, 0)}
          relDelta={kpis.net_loc?.rel}
          higherIsBetter
          sparkValues={trend.map((d) => Number(d.net_loc ?? 0))}
          sparkColor="#22c55e"
          footLeft={`上期 ${num(kpis.net_loc?.prev, 0)} 行`}
          footRight={
            dist.net_loc?.p50 !== null && dist.net_loc?.p50 !== undefined
              ? `单次 P50 ${num(dist.net_loc.p50, 0)} 行`
              : undefined
          }
          tip={`覆盖 ${num(coverage.people, 0)} 名成员、${num(coverage.projects, 0)} 个项目、${num(coverage.sessions, 0)} 条记录`}
        />
        <HeroKpiTile
          label="千行代码成本"
          value={money(kpis.cpe?.value)}
          valClass="metric-val-cost"
          relDelta={kpis.cpe?.rel}
          higherIsBetter={false}
          footLeft="Σ计费总成本 / Σ千行净增代码"
          footRight={
            dist.cpe?.p50 !== null && dist.cpe?.p50 !== undefined
              ? `P50 ${money(dist.cpe.p50)}`
              : undefined
          }
          tip="按 Σ总成本 / (Σ净增行 / 1000) 重算，杜绝小会话均值拉偏"
        />
        <HeroKpiTile
          label="团队综合 TCER"
          value={num(kpis.tcer?.value, 2)}
          valClass="metric-val-compound"
          relDelta={kpis.tcer?.rel}
          higherIsBetter
          footLeft="Σ净增行 / Σ百万有效 Token"
          footRight={
            dist.tcer?.p50 !== null && dist.tcer?.p50 !== undefined
              ? `P50 ${num(dist.tcer.p50, 1)}`
              : undefined
          }
          tip={`单会话 TCER 分位：P50 ${num(dist.tcer?.p50, 1)}，P90 ${num(dist.tcer?.p90, 1)}`}
        />
        <HeroKpiTile
          label="缓存命中率与反事实净省"
          value={pct(cache.chr)}
          footLeft={
            savedUsd !== null
              ? `净省 ${money(savedUsd)}`
              : "待上传 Token 细分明细"
          }
          footRight={
            savingsPct !== null
              ? `省 ${savingsPct.toFixed(1)}%`
              : undefined
          }
          tip="反事实核算：按各会话主力模型全价输入费率重算无缓存原价，减去实付计费（含缓存写溢价）得出真实净节省"
        />
      </div>

      {/* Langfuse Pulse Daily Outlier Strip */}
      {pulseBuckets.length >= 2 && (
        <PulseOutlierStrip
          buckets={pulseBuckets}
          modes={[
            { id: "cost", label: "成本" },
            { id: "loc", label: "净增行" },
            { id: "sessions", label: "会话" },
            { id: "tokens", label: "Token" },
          ]}
          activeMode={pulseMode}
          onModeChange={(id) => setPulseMode(id as ExecPulseMode)}
          selectedRange={pulseRange}
          onSelectRange={setPulseRange}
          formatValue={
            pulseMode === "cost"
              ? (v) => money(v, 2)
              : (v) => compactTelemetryNum(Math.round(v))
          }
        />
      )}

      {/* Linear Insights Percentile & Dual-Axis Trend Explorer */}
      {trend.length > 0 && (
        <MultiSeriesLineChart
          title="每日投入产出与分位数走势"
          headerRight={
            <div className="pill-strip">
              {(
                [
                  { id: "dual", label: "成本 + 净增双轴" },
                  { id: "cost", label: "计费成本" },
                  { id: "loc", label: "净增代码行" },
                  { id: "cpe", label: "千行成本" },
                  { id: "tcer", label: "TCER" },
                ] as { id: ExecChartMode; label: string }[]
              ).map((m) => (
                <button
                  key={m.id}
                  type="button"
                  className={`pill-btn ${chartMode === m.id ? "active" : ""}`}
                  onClick={() => setChartMode(m.id)}
                >
                  {m.label}
                </button>
              ))}
            </div>
          }
          points={explorerConfig.points}
          primary={explorerConfig.primary}
          secondary={explorerConfig.secondary}
          dualAxis={explorerConfig.dualAxis}
          percentiles={explorerConfig.percentiles}
          height={232}
        />
      )}

      {/* Helicone 4-Segment Token & Counterfactual Cache Economics Card */}
      {sumSegTok > 0 && (
        <div className="card">
          <div className="card-header">
            <h3 className="card-title">Token 结构与缓存反事实经济账本</h3>
            <span className="tcer-num" style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
              累计有效 Token {compactTelemetryNum(sumSegTok)}
            </span>
          </div>

          <div className="srv-cache-grid">
            <div>
              <div className="token-comp-bar">
                {crTok > 0 && (
                  <div
                    style={{
                      width: `${(crTok / sumSegTok) * 100}%`,
                      background: "#10b981",
                    }}
                    title={`缓存读 ${crTok.toLocaleString()} (${((crTok / sumSegTok) * 100).toFixed(1)}%)`}
                  />
                )}
                {cwTok > 0 && (
                  <div
                    style={{
                      width: `${(cwTok / sumSegTok) * 100}%`,
                      background: "#f59e0b",
                    }}
                    title={`缓存写 ${cwTok.toLocaleString()} (${((cwTok / sumSegTok) * 100).toFixed(1)}%)`}
                  />
                )}
                {inTok > 0 && (
                  <div
                    style={{
                      width: `${(inTok / sumSegTok) * 100}%`,
                      background: "#3b82f6",
                    }}
                    title={`常规输入 ${inTok.toLocaleString()} (${((inTok / sumSegTok) * 100).toFixed(1)}%)`}
                  />
                )}
                {outTok > 0 && (
                  <div
                    style={{
                      width: `${(outTok / sumSegTok) * 100}%`,
                      background: "#38bdf8",
                    }}
                    title={`生成输出 ${outTok.toLocaleString()} (${((outTok / sumSegTok) * 100).toFixed(1)}%)`}
                  />
                )}
              </div>

              <div className="token-comp-legend tcer-num">
                <span className="token-comp-item">
                  <i style={{ background: "#10b981" }} />
                  缓存读 <strong>{compactTelemetryNum(crTok)}</strong> (
                  {((crTok / sumSegTok) * 100).toFixed(1)}%)
                </span>
                <span className="token-comp-item">
                  <i style={{ background: "#f59e0b" }} />
                  缓存写 <strong>{compactTelemetryNum(cwTok)}</strong> (
                  {((cwTok / sumSegTok) * 100).toFixed(1)}%)
                </span>
                <span className="token-comp-item">
                  <i style={{ background: "#3b82f6" }} />
                  常规输入 <strong>{compactTelemetryNum(inTok)}</strong> (
                  {((inTok / sumSegTok) * 100).toFixed(1)}%)
                </span>
                <span className="token-comp-item">
                  <i style={{ background: "#38bdf8" }} />
                  输出 <strong>{compactTelemetryNum(outTok)}</strong> (
                  {((outTok / sumSegTok) * 100).toFixed(1)}%)
                </span>
              </div>
            </div>

            {uncachedUsd !== null && actualUsd !== null && savedUsd !== null && (
              <div className="srv-cost-bars tcer-num">
                <div className="srv-cost-bar-row">
                  <span style={{ color: "var(--fg-secondary)" }}>无缓存原价</span>
                  <div className="share-bar-track">
                    <div
                      className="share-bar-fill"
                      style={{
                        width: `${
                          Math.max(uncachedUsd, actualUsd) > 0
                            ? (uncachedUsd / Math.max(uncachedUsd, actualUsd)) *
                              100
                            : 0
                        }%`,
                        background: "rgba(148, 163, 184, 0.55)",
                      }}
                    />
                  </div>
                  <strong style={{ textAlign: "right" }}>
                    {money(uncachedUsd)}
                  </strong>
                </div>

                <div className="srv-cost-bar-row">
                  <span style={{ color: "var(--fg-secondary)" }}>实际计费</span>
                  <div className="share-bar-track">
                    <div
                      className="share-bar-fill"
                      style={{
                        width: `${
                          Math.max(uncachedUsd, actualUsd) > 0
                            ? (actualUsd / Math.max(uncachedUsd, actualUsd)) *
                              100
                            : 0
                        }%`,
                        background: "#f59e0b",
                      }}
                    />
                  </div>
                  <strong
                    className="metric-val-cost"
                    style={{ textAlign: "right" }}
                  >
                    {money(actualUsd)}
                  </strong>
                </div>

                <div
                  style={{
                    display: "flex",
                    justifyContent: "space-between",
                    alignItems: "center",
                    fontSize: 11.5,
                    paddingTop: 2,
                  }}
                >
                  <span style={{ color: "var(--fg-muted)" }}>
                    扣除缓存写溢价后真实净效
                  </span>
                  <Badge tone={savedUsd >= 0 ? "success" : "warn"}>
                    {savedUsd >= 0
                      ? `净省 ${money(savedUsd)}${
                          savingsPct !== null
                            ? ` (${savingsPct.toFixed(1)}%)`
                            : ""
                        }`
                      : `溢价超支 ${money(Math.abs(savedUsd))}`}
                  </Badge>
                </div>
              </div>
            )}
          </div>
        </div>
      )}

      {projects.length > 0 && (
        <div className="data-table-wrap">
          <div className="srv-table-headbar">
            <span className="srv-table-title tcer-num">
              各项目成本份额与产出效率 ({projects.length})
            </span>
          </div>
          <table className="data-table">
            <thead>
              <tr>
                <th>项目</th>
                <th className="num">会话数</th>
                <th className="num">计费成本</th>
                <th className="num">成本占比</th>
                <th className="num">净增代码行</th>
                <th className="num">千行成本</th>
                <th className="num">缓存命中</th>
                <th className="num">TCER</th>
              </tr>
            </thead>
            <tbody>
              {projects.map((p, i) => {
                const pName = String(p.project ?? p.key ?? "-");
                const share = Number(p.cost_share ?? 0);
                const locVal = Number(p.net_loc ?? 0);
                return (
                  <tr key={i}>
                    <td>
                      <button
                        type="button"
                        className="srv-entity-btn"
                        onClick={() =>
                          onApplyFilter?.({ projects: [pName] })
                        }
                      >
                        {pName}
                      </button>
                    </td>
                    <td className="num">{num(p.sessions, 0)}</td>
                    <td className="num metric-val-cost">{money(p.cost_usd)}</td>
                    <td className="num">
                      <ShareNumCell
                        text={pct(p.cost_share)}
                        ratio={share}
                        color="#f59e0b"
                      />
                    </td>
                    <td className="num">
                      <ShareNumCell
                        text={num(p.net_loc, 0)}
                        ratio={Math.max(0, locVal) / maxProjLoc}
                        color="#22c55e"
                      />
                    </td>
                    <td className="num">{money(p.cpe)}</td>
                    <td className="num">{pct(p.chr)}</td>
                    <td className="num metric-val-compound">
                      {num(p.tcer, 2)}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

/* ==========================================================================
   3. 工程效能 (Engineering Quality Trends, Weak Spots & People/Model Matrices)
   ========================================================================== */

type PeopleSortKey =
  | "sessions"
  | "net_loc"
  | "cost_usd"
  | "chr"
  | "tcer"
  | "churn_ratio"
  | "tool_error_rate";

type ModelSortKey =
  | "sessions"
  | "cost_usd"
  | "chr"
  | "tcer"
  | "churn_ratio"
  | "tool_error_rate";

export function EngineeringBoard({
  filters,
  onApplyFilter,
}: {
  filters: GlobalFilters;
  onApplyFilter?: (patch: Partial<GlobalFilters>) => void;
}) {
  const [data, setData] = useState<Record<string, unknown> | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [reloadTick, setReloadTick] = useState(0);
  const [sortKey, setSortKey] = useState<PeopleSortKey>("net_loc");
  const [sortDesc, setSortDesc] = useState<boolean>(true);
  const [mSortKey, setMSortKey] = useState<ModelSortKey>("cost_usd");
  const [mSortDesc, setMSortDesc] = useState<boolean>(true);

  useEffect(() => {
    let cancelled = false;
    setError(null);
    serverApi
      .engineering(filters)
      .then((res) => {
        if (!cancelled) setData(res);
      })
      .catch((err) => {
        if (!cancelled) setError(srvErrText(err));
      });
    return () => {
      cancelled = true;
    };
  }, [filters, reloadTick]);

  const people = (data?.people as Record<string, unknown>[]) || [];
  const models = (data?.models as Record<string, unknown>[]) || [];
  const qualityTrend = (data?.quality_trend as Record<string, unknown>[]) || [];
  const adoptionTrend =
    (data?.adoption_trend as Record<string, unknown>[]) || [];

  const sortedPeople = useMemo(() => {
    const arr = [...people];
    arr.sort((a, b) => {
      const av =
        a[sortKey] !== null && a[sortKey] !== undefined
          ? Number(a[sortKey])
          : -Infinity;
      const bv =
        b[sortKey] !== null && b[sortKey] !== undefined
          ? Number(b[sortKey])
          : -Infinity;
      return sortDesc ? bv - av : av - bv;
    });
    return arr;
  }, [people, sortKey, sortDesc]);

  const sortedModels = useMemo(() => {
    const arr = [...models];
    arr.sort((a, b) => {
      const av =
        a[mSortKey] !== null && a[mSortKey] !== undefined
          ? Number(a[mSortKey])
          : -Infinity;
      const bv =
        b[mSortKey] !== null && b[mSortKey] !== undefined
          ? Number(b[mSortKey])
          : -Infinity;
      return mSortDesc ? bv - av : av - bv;
    });
    return arr;
  }, [models, mSortKey, mSortDesc]);

  if (!data && error) {
    return (
      <EmptyState
        title="工程效能看板加载失败"
        description={error}
        action={
          <button
            type="button"
            className="btn btn-sm btn-primary"
            onClick={() => setReloadTick((t) => t + 1)}
          >
            重新加载
          </button>
        }
      />
    );
  }
  if (!data) return <div className="card">正在计算工程质量矩阵…</div>;

  const kpis = (data.kpis as Record<string, Record<string, unknown>>) || {};
  const dist =
    (data.distributions as Record<string, Record<string, unknown>>) || {};
  const weakSpots = (data.weak_spots as Record<string, unknown>[]) || [];

  const maxPersonLoc = Math.max(
    1,
    ...people.map((p) => Math.max(0, Number(p.net_loc ?? 0))),
  );
  const maxModelCost = Math.max(
    1e-9,
    ...models.map((m) => Math.max(0, Number(m.cost_usd ?? 0))),
  );

  const toggleSort = (k: PeopleSortKey) => {
    if (sortKey === k) setSortDesc((d) => !d);
    else {
      setSortKey(k);
      setSortDesc(true);
    }
  };
  const sortArrow = (k: PeopleSortKey) =>
    sortKey === k ? (sortDesc ? " ▾" : " ▴") : "";

  const toggleMSort = (k: ModelSortKey) => {
    if (mSortKey === k) setMSortDesc((d) => !d);
    else {
      setMSortKey(k);
      setMSortDesc(true);
    }
  };
  const mSortArrow = (k: ModelSortKey) =>
    mSortKey === k ? (mSortDesc ? " ▾" : " ▴") : "";

  return (
    <div className="srv-stack">
      <div className="srv-hero-grid">
        <HeroKpiTile
          label="活跃工程师"
          value={num(kpis.active_people?.value ?? people.length, 0)}
          relDelta={kpis.active_people?.rel}
          higherIsBetter
          footLeft={`上期 ${num(kpis.active_people?.prev, 0)} 人`}
        />
        <HeroKpiTile
          label="总会话数"
          value={num(kpis.sessions?.value, 0)}
          relDelta={kpis.sessions?.rel}
          higherIsBetter
          sparkValues={adoptionTrend.map((d) => Number(d.sessions ?? 0))}
          sparkColor="#3b82f6"
          footLeft={`上期 ${num(kpis.sessions?.prev, 0)} 条`}
        />
        <HeroKpiTile
          label="团队自返工率"
          value={pct(kpis.churn_ratio?.value)}
          relDelta={kpis.churn_ratio?.rel}
          higherIsBetter={false}
          sparkValues={qualityTrend.map(
            (d) => Number(d.churn_ratio ?? 0) * 100,
          )}
          sparkColor="#f59e0b"
          footLeft={`上期 ${pct(kpis.churn_ratio?.prev)}`}
          footRight={
            dist.churn_ratio?.p50 !== null &&
            dist.churn_ratio?.p50 !== undefined
              ? `P50 ${pct(dist.churn_ratio.p50)}`
              : undefined
          }
          tip={`按新增代码行数加权汇总本会话自删改比例；单会话 P90 ${pct(dist.churn_ratio?.p90)}`}
        />
        <HeroKpiTile
          label="工具调用错误率"
          value={pct(kpis.tool_error_rate?.value)}
          relDelta={kpis.tool_error_rate?.rel}
          higherIsBetter={false}
          sparkValues={qualityTrend.map(
            (d) => Number(d.tool_error_rate ?? 0) * 100,
          )}
          sparkColor="#ef4444"
          footLeft={`上期 ${pct(kpis.tool_error_rate?.prev)}`}
          footRight={
            dist.tool_error_rate?.p50 !== null &&
            dist.tool_error_rate?.p50 !== undefined
              ? `P50 ${pct(dist.tool_error_rate.p50)}`
              : undefined
          }
          tip={`Σ失败调用 / Σ总工具调用；单会话 P90 ${pct(dist.tool_error_rate?.p90)}`}
        />
        <HeroKpiTile
          label="先读后写率"
          value={pct(kpis.read_before_write?.value)}
          relDelta={kpis.read_before_write?.rel}
          higherIsBetter
          footLeft={`上期 ${pct(kpis.read_before_write?.prev)}`}
          footRight={
            dist.read_before_write?.p50 !== null &&
            dist.read_before_write?.p50 !== undefined
              ? `P50 ${pct(dist.read_before_write.p50)}`
              : undefined
          }
          tip="修改文件前已读取过该文件的会话中位数水平"
        />
      </div>

      {weakSpots.length > 0 && (
        <div className="card">
          <div className="card-header">
            <h3 className="card-title">
              工程质量薄弱点聚焦（超出团队均值 20% 且样本 ≥5 会话）
            </h3>
          </div>
          <div style={{ display: "flex", gap: 10, flexWrap: "wrap" }}>
            {weakSpots.map((w, idx) => {
              const meta = weakSpotMeta(String(w.kind ?? w.label ?? ""));
              const subj = String(
                w.subject ?? w.target ?? w.key ?? "未标注",
              );
              return (
                <button
                  key={idx}
                  type="button"
                  className="btn btn-sm tcer-num"
                  style={{
                    borderColor: "rgba(245, 158, 11, 0.36)",
                    background: "rgba(245, 158, 11, 0.11)",
                    color: "#fde68a",
                  }}
                  title="点击按此对象切片筛选"
                  onClick={() =>
                    onApplyFilter?.(
                      meta.entityKind === "person"
                        ? { persons: [subj] }
                        : { projects: [subj] },
                    )
                  }
                >
                  <strong>{meta.label}</strong>
                  <span>{subj}</span>
                  <span>
                    {pct(w.value)} (团队 {pct(w.team)}
                    {w.sessions ? `，${num(w.sessions, 0)} 会话` : ""})
                  </span>
                </button>
              );
            })}
          </div>
        </div>
      )}

      {(qualityTrend.length >= 2 || adoptionTrend.length >= 2) && (
        <div className="srv-grid-2">
          {qualityTrend.length >= 2 && (
            <MultiSeriesLineChart
              title="每日交付质量走势（返工率与工具错误率）"
              points={qualityTrend.map((d) => ({
                xLabel: fmtDayLabel(d),
                title: `日期 ${fmtDayLabel(d)}`,
                y1: Number(d.churn_ratio ?? 0) * 100,
                y2: Number(d.tool_error_rate ?? 0) * 100,
              }))}
              primary={{
                label: "自返工率",
                color: "#f59e0b",
                format: (v) => `${v.toFixed(1)}%`,
              }}
              secondary={{
                label: "工具错误率",
                color: "#ef4444",
                format: (v) => `${v.toFixed(1)}%`,
              }}
              dualAxis={false}
              height={212}
            />
          )}
          {adoptionTrend.length >= 2 && (
            <MultiSeriesLineChart
              title="每日采用频次与代码净增走势"
              points={adoptionTrend.map((d) => ({
                xLabel: fmtDayLabel(d),
                title: `日期 ${fmtDayLabel(d)}`,
                y1: Number(d.sessions ?? 0),
                y2: Number(d.net_loc ?? 0),
              }))}
              primary={{
                label: "会话数",
                color: "#3b82f6",
                format: (v) => String(Math.round(v)),
              }}
              secondary={{
                label: "净增代码行",
                color: "#22c55e",
                unit: "行",
                format: (v) => compactTelemetryNum(Math.round(v)),
              }}
              dualAxis
              height={212}
            />
          )}
        </div>
      )}

      <div className="srv-grid-2">
        <div className="data-table-wrap">
          <div className="srv-table-headbar">
            <span className="srv-table-title tcer-num">
              成员协作效率矩阵 ({people.length})
            </span>
            <span
              style={{
                fontSize: 11,
                color: "var(--fg-muted)",
              }}
            >
              点击成员切片，点击表头排序
            </span>
          </div>
          <table className="data-table">
            <thead>
              <tr>
                <th>成员</th>
                <th
                  className="num srv-th-sort"
                  onClick={() => toggleSort("sessions")}
                >
                  会话{sortArrow("sessions")}
                </th>
                <th
                  className="num srv-th-sort"
                  onClick={() => toggleSort("net_loc")}
                >
                  净增行{sortArrow("net_loc")}
                </th>
                <th
                  className="num srv-th-sort"
                  onClick={() => toggleSort("cost_usd")}
                >
                  成本{sortArrow("cost_usd")}
                </th>
                <th
                  className="num srv-th-sort"
                  onClick={() => toggleSort("chr")}
                >
                  缓存率{sortArrow("chr")}
                </th>
                <th
                  className="num srv-th-sort"
                  onClick={() => toggleSort("tcer")}
                >
                  TCER{sortArrow("tcer")}
                </th>
                <th
                  className="num srv-th-sort"
                  onClick={() => toggleSort("churn_ratio")}
                >
                  返工率{sortArrow("churn_ratio")}
                </th>
                <th
                  className="num srv-th-sort"
                  onClick={() => toggleSort("tool_error_rate")}
                >
                  错误率{sortArrow("tool_error_rate")}
                </th>
              </tr>
            </thead>
            <tbody>
              {sortedPeople.map((p, i) => {
                const pName = String(p.display ?? p.person ?? p.key ?? "-");
                const locVal = Number(p.net_loc ?? 0);
                return (
                  <tr key={i}>
                    <td>
                      <button
                        type="button"
                        className="srv-entity-btn"
                        onClick={() =>
                          onApplyFilter?.({ persons: [pName] })
                        }
                      >
                        {pName}
                      </button>
                    </td>
                    <td className="num">{num(p.sessions, 0)}</td>
                    <td className="num">
                      <ShareNumCell
                        text={num(p.net_loc, 0)}
                        ratio={Math.max(0, locVal) / maxPersonLoc}
                        color="#3b82f6"
                      />
                    </td>
                    <td className="num metric-val-cost">{money(p.cost_usd)}</td>
                    <td className="num">{pct(p.chr)}</td>
                    <td className="num metric-val-compound">
                      {num(p.tcer, 2)}
                    </td>
                    <td className="num">{pct(p.churn_ratio)}</td>
                    <td className="num">{pct(p.tool_error_rate)}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>

        <div className="data-table-wrap">
          <div className="srv-table-headbar">
            <span className="srv-table-title tcer-num">
              模型实战效能排行 ({models.length})
            </span>
            <span style={{ fontSize: 11, color: "var(--fg-muted)" }}>
              点击表头排序
            </span>
          </div>
          <table className="data-table">
            <thead>
              <tr>
                <th>模型</th>
                <th
                  className="num srv-th-sort"
                  onClick={() => toggleMSort("sessions")}
                >
                  会话{mSortArrow("sessions")}
                </th>
                <th
                  className="num srv-th-sort"
                  onClick={() => toggleMSort("cost_usd")}
                >
                  成本{mSortArrow("cost_usd")}
                </th>
                <th
                  className="num srv-th-sort"
                  onClick={() => toggleMSort("chr")}
                >
                  缓存命中{mSortArrow("chr")}
                </th>
                <th
                  className="num srv-th-sort"
                  onClick={() => toggleMSort("tcer")}
                >
                  TCER{mSortArrow("tcer")}
                </th>
                <th
                  className="num srv-th-sort"
                  onClick={() => toggleMSort("churn_ratio")}
                >
                  返工率{mSortArrow("churn_ratio")}
                </th>
                <th
                  className="num srv-th-sort"
                  onClick={() => toggleMSort("tool_error_rate")}
                >
                  错误率{mSortArrow("tool_error_rate")}
                </th>
              </tr>
            </thead>
            <tbody>
              {sortedModels.map((m, i) => {
                const costVal = Number(m.cost_usd ?? 0);
                return (
                  <tr key={i}>
                    <td>
                      <ServerModelCell
                        display={m.display ?? m.model ?? m.key}
                        rawModel={m.model ?? m.key}
                      />
                    </td>
                    <td className="num">{num(m.sessions, 0)}</td>
                    <td className="num">
                      <ShareNumCell
                        text={money(m.cost_usd)}
                        ratio={Math.max(0, costVal) / maxModelCost}
                        color="#f59e0b"
                        className="metric-val-cost"
                      />
                    </td>
                    <td className="num">{pct(m.chr)}</td>
                    <td className="num metric-val-compound">
                      {num(m.tcer, 2)}
                    </td>
                    <td className="num">{pct(m.churn_ratio)}</td>
                    <td className="num">{pct(m.tool_error_rate)}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </div>
    </div>
  );
}

/* ==========================================================================
   4. 问题诊断 & 分层 Bootstrap 决策实验室 (Diagnosis & Stratified Forest Plot)
   ========================================================================== */

export function DiagnosisAndLabBoard({
  filters,
  onApplyFilter,
}: {
  filters: GlobalFilters;
  onApplyFilter?: (patch: Partial<GlobalFilters>) => void;
}) {
  const [diag, setDiag] = useState<Record<string, unknown> | null>(null);
  const [dims, setDims] = useState<{
    dimensions: { key: string; label: string; hint?: string }[];
    metrics: {
      key: string;
      label: string;
      fmt?: string;
      higher_is_better?: boolean;
      hint?: string;
    }[];
  } | null>(null);
  const [selDim, setSelDim] = useState("model");
  const [selMetric, setSelMetric] = useState("tcer");
  const [cmp, setCmp] = useState<Record<string, unknown> | null>(null);
  const [findings, setFindings] = useState<Record<string, unknown>[]>([]);
  const [covNotes, setCovNotes] = useState<Record<string, unknown>[]>([]);
  const [showCovNotes, setShowCovNotes] = useState(false);

  useEffect(() => {
    let cancelled = false;
    serverApi
      .diagnosis(filters)
      .then((res) => {
        if (!cancelled) setDiag(res);
      })
      .catch(() => {});
    serverApi
      .dimensions()
      .then((d) => {
        if (cancelled) return;
        const typed = d as {
          dimensions: { key: string; label: string; hint?: string }[];
          metrics: {
            key: string;
            label: string;
            fmt?: string;
            higher_is_better?: boolean;
            hint?: string;
          }[];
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
      .then((res) => {
        if (cancelled) return;
        const list =
          ((res.findings ?? res.recommendations) as Record<
            string,
            unknown
          >[]) || [];
        setFindings(list);
        setCovNotes((res.coverage as Record<string, unknown>[]) || []);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [filters]);

  useEffect(() => {
    let cancelled = false;
    serverApi
      .compare(filters, selDim, selMetric)
      .then((res) => {
        if (!cancelled) setCmp(res);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [filters, selDim, selMetric]);

  const domains = (diag?.domains as Record<string, unknown>[]) || [];
  const counts = (diag?.counts as Record<string, unknown>) || {};
  const cohorts = (cmp?.cohorts as Record<string, unknown>[]) || [];
  const fmtCode = String(cmp?.fmt ?? "float2");
  const higherIsBetter =
    cmp?.higher_is_better === undefined
      ? true
      : Boolean(cmp.higher_is_better);

  // Symmetric CI domain around 0 so the vertical 0 baseline sits cleanly at 50%
  const ciExtent = useMemo(() => {
    let maxAbs = 0;
    for (const c of cohorts) {
      if (c.ci_low !== null && c.ci_low !== undefined) {
        maxAbs = Math.max(maxAbs, Math.abs(Number(c.ci_low)));
      }
      if (c.ci_high !== null && c.ci_high !== undefined) {
        maxAbs = Math.max(maxAbs, Math.abs(Number(c.ci_high)));
      }
      if (c.diff !== null && c.diff !== undefined) {
        maxAbs = Math.max(maxAbs, Math.abs(Number(c.diff)));
      }
    }
    const pad = maxAbs > 0 ? maxAbs * 1.15 : 1;
    return { min: -pad, max: pad };
  }, [cohorts]);

  // Global P25..P75 domain across cohorts for visual IQR bars
  const iqrDomain = useMemo(() => {
    let lo = Infinity;
    let hi = -Infinity;
    for (const c of cohorts) {
      const st = (c.stats as Record<string, unknown>) || {};
      for (const k of ["p25", "median", "p75"] as const) {
        const v = Number(st[k]);
        if (st[k] !== null && st[k] !== undefined && Number.isFinite(v)) {
          lo = Math.min(lo, v);
          hi = Math.max(hi, v);
        }
      }
    }
    if (!Number.isFinite(lo) || !Number.isFinite(hi)) return { min: 0, max: 1 };
    const span = Math.max(1e-6, hi - lo);
    return { min: Math.min(0, lo), max: hi + span * 0.1 };
  }, [cohorts]);

  const renderCohortEntity = (label: string) => {
    if (selDim === "model") {
      return <ServerModelCell display={label} rawModel={label} />;
    }
    if (selDim === "source") {
      return <ServerSourceChip source={label} />;
    }
    if (selDim === "project") {
      return (
        <button
          type="button"
          className="srv-entity-btn"
          onClick={() => onApplyFilter?.({ projects: [label] })}
        >
          {label}
        </button>
      );
    }
    if (selDim === "person") {
      return (
        <button
          type="button"
          className="srv-entity-btn"
          onClick={() => onApplyFilter?.({ persons: [label] })}
        >
          {label}
        </button>
      );
    }
    return <span style={{ fontWeight: 600 }}>{label}</span>;
  };

  return (
    <div className="srv-stack">
      {/* 6-Domain Manager Diagnosis */}
      <div className="card">
        <div className="card-header">
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 10,
              flexWrap: "wrap",
            }}
          >
            <h3 className="card-title">六域健康度自动诊断</h3>
            <div style={{ display: "inline-flex", gap: 6 }}>
              {Number(counts.high ?? 0) > 0 && (
                <Badge tone="danger">告警 {num(counts.high, 0)}</Badge>
              )}
              {Number(counts.medium ?? 0) > 0 && (
                <Badge tone="warn">预警 {num(counts.medium, 0)}</Badge>
              )}
              {Number(counts.low ?? 0) > 0 && (
                <Badge tone="native">关注 {num(counts.low, 0)}</Badge>
              )}
              <Badge tone="success">健康 {num(counts.ok ?? 0, 0)}</Badge>
            </div>
          </div>

          {Boolean(diag?.caveat) && (
            <span
              className="srv-info-hint"
              title={String(diag?.caveat ?? "")}
            >
              <Info size={11} />
              观测相关性口径说明
            </span>
          )}
        </div>

        <div className="srv-grid-3" style={{ alignItems: "start" }}>
          {[...domains]
            .sort((a, b) => {
              const am =
                ((a.findings as unknown[] | undefined)?.length ?? 0) >= 2
                  ? 1
                  : 0;
              const bm =
                ((b.findings as unknown[] | undefined)?.length ?? 0) >= 2
                  ? 1
                  : 0;
              return am - bm;
            })
            .map((dom) => {
              const domFindings =
                (dom.findings as Record<string, unknown>[]) || [];
              const isMulti = domFindings.length >= 2;
              const topSev = String(domFindings[0]?.severity ?? "ok");
              const topMeta = severityBadge(topSev);
              return (
                <div
                  key={String(dom.key)}
                  className={`srv-rail-card ${topMeta.rail}`}
                  style={isMulti ? { gridColumn: "1 / -1" } : undefined}
                >
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                    }}
                  >
                    <strong style={{ fontSize: 13 }}>
                      {String(dom.label)}
                      {isMulti ? ` (${domFindings.length})` : ""}
                    </strong>
                    <Badge tone={topMeta.tone}>{topMeta.label}</Badge>
                  </div>

                  <div
                    style={
                      isMulti
                        ? {
                            display: "grid",
                            gridTemplateColumns:
                              "repeat(auto-fit, minmax(300px, 1fr))",
                            gap: 10,
                            alignItems: "start",
                            marginTop: 4,
                          }
                        : {
                            display: "flex",
                            flexDirection: "column",
                            gap: 6,
                          }
                    }
                  >
                    {domFindings.map((f, i) => {
                      const sb = severityBadge(String(f.severity ?? "ok"));
                      const detailLines: string[] = Array.isArray(f.detail)
                        ? (f.detail as unknown[])
                            .map((x) => String(x ?? "").trim())
                            .filter(Boolean)
                        : f.detail
                          ? [String(f.detail).trim()].filter(Boolean)
                          : [];
                      const actionStr = String(f.action ?? "").trim();
                      return (
                        <div
                          key={i}
                          style={
                            isMulti
                              ? {
                                  display: "flex",
                                  flexDirection: "column",
                                  gap: 4,
                                  fontSize: 12,
                                  padding: "9px 11px",
                                  borderRadius: 6,
                                  background: "rgba(255, 255, 255, 0.024)",
                                  border: "1px solid var(--border-subtle)",
                                }
                              : {
                                  display: "flex",
                                  flexDirection: "column",
                                  gap: 3,
                                  fontSize: 12,
                                }
                          }
                        >
                          <div
                            style={{
                              display: "flex",
                              alignItems: "center",
                              gap: 6,
                              flexWrap: "wrap",
                            }}
                          >
                            {isMulti && <Badge tone={sb.tone}>{sb.label}</Badge>}
                            {String(f.title ?? "") !== "健康" && (
                              <strong>{String(f.title ?? "")}</strong>
                            )}
                          </div>
                          {detailLines.map((line, li) => (
                            <div
                              key={li}
                              className="tcer-num"
                              style={{ color: "var(--fg-secondary)" }}
                            >
                              {line}
                            </div>
                          ))}
                          {actionStr && (
                            <div className="srv-action-box">{actionStr}</div>
                          )}
                        </div>
                      );
                    })}
                  </div>
                </div>
              );
            })}
        </div>
      </div>

      {/* Automated Decision Lab Recommendations (/api/insights -> findings) */}
      {(findings.length > 0 || covNotes.length > 0) && (
        <div className="card">
          <div className="card-header">
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <h3 className="card-title">数据驱动配置调优建议</h3>
              <Badge tone="native">{findings.length} 项显著线索</Badge>
            </div>
            {covNotes.length > 0 && (
              <button
                type="button"
                className="btn btn-xs"
                onClick={() => setShowCovNotes((v) => !v)}
              >
                {showCovNotes ? "收起样本覆盖说明" : `未解锁对比维度 (${covNotes.length})`}
              </button>
            )}
          </div>

          {findings.length === 0 ? (
            <div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
              当前各配置维度尚未检出跨出 95% 置信区间且幅度 ≥10% 的显著优劣差异。
            </div>
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              {findings.map((r, i) => {
                const sb = severityBadge(String(r.severity ?? "medium"));
                const evList = Array.isArray(r.evidence)
                  ? (r.evidence as string[])
                  : [];
                const cavList = Array.isArray(r.caveats)
                  ? (r.caveats as string[])
                  : [];
                const dimKey = String(r.dimension ?? "");
                const canJumpDim =
                  dims?.dimensions?.some((d) => d.key === dimKey) ?? false;
                return (
                  <div key={i} className={`srv-rail-card ${sb.rail}`}>
                    <div
                      style={{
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
                          gap: 7,
                          flexWrap: "wrap",
                        }}
                      >
                        <Badge tone={sb.tone}>{sb.label}</Badge>
                        {Boolean(r.grade_label) && (
                          <Badge tone="neutral">{String(r.grade_label)}</Badge>
                        )}
                        {Boolean(r.dimension_label) && (
                          <Badge tone="orch">{String(r.dimension_label)}</Badge>
                        )}
                        <strong style={{ fontSize: 13 }}>
                          {String(r.title ?? "")}
                        </strong>
                      </div>

                      {canJumpDim && (
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() => setSelDim(dimKey)}
                        >
                          在实验室对比
                          <ArrowRight size={11} />
                        </button>
                      )}
                    </div>

                    {Boolean(r.action) && (
                      <div style={{ fontSize: 12.5, color: "var(--fg-primary)" }}>
                        {String(r.action)}
                      </div>
                    )}

                    {evList.map((ev, ei) => (
                      <div
                        key={ei}
                        className="tcer-num"
                        style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}
                      >
                        {ev}
                      </div>
                    ))}

                    {cavList.map((cv, ci) => (
                      <div
                        key={ci}
                        style={{ fontSize: 11.5, color: "#fcd34d" }}
                      >
                        {cv}
                      </div>
                    ))}
                  </div>
                );
              })}
            </div>
          )}

          {showCovNotes && covNotes.length > 0 && (
            <div
              style={{
                marginTop: 12,
                paddingTop: 10,
                borderTop: "1px solid var(--border-subtle)",
                display: "flex",
                gap: 8,
                flexWrap: "wrap",
              }}
            >
              {covNotes.map((cn, idx) => (
                <Badge
                  key={idx}
                  tone="neutral"
                  title={String(cn.detail ?? "")}
                >
                  {String(cn.dimension_label ?? cn.dimension)}：
                  {String(cn.reason ?? "")}
                </Badge>
              ))}
            </div>
          )}
        </div>
      )}

      {/* Stratified Bootstrap Decision Lab */}
      <div className="card">
        <div className="card-header">
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 10,
              flexWrap: "wrap",
            }}
          >
            <h3 className="card-title">分层重采样对照实验室</h3>
            <Badge tone={higherIsBetter ? "success" : "warn"}>
              {higherIsBetter ? "指标越高越优 ↑" : "指标越低越优 ↓"}
            </Badge>
            <span
              className="srv-info-hint"
              title={String(
                cmp?.caveat ??
                  "按（任务类型 × 会话规模三分位 S/M/L）分层精度加权，固定种子 1000 次重采样求 95% 置信区间；置信区间跨 0 一律不作优劣排名",
              )}
            >
              <Info size={11} />
              任务类型×规模分层 / 1000 次重采样 95% 区间
            </span>
          </div>

          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <select
              className="select"
              value={selDim}
              onChange={(e) => setSelDim(e.target.value)}
            >
              {(dims?.dimensions ?? []).map((d) => (
                <option key={d.key} value={d.key}>
                  对比维度：{d.label}
                </option>
              ))}
            </select>
            <select
              className="select"
              value={selMetric}
              onChange={(e) => setSelMetric(e.target.value)}
            >
              {(dims?.metrics ?? [])
                .filter((m) => m.key !== "score")
                .map((m) => (
                  <option key={m.key} value={m.key}>
                    目标指标：{m.label}
                  </option>
                ))}
            </select>
          </div>
        </div>

        {cohorts.length === 0 ? (
          <EmptyState title="当前筛选条件下样本不足以构成最小分层对照分组" />
        ) : (
          <div className="data-table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>分组 ({String(cmp?.dimension_label ?? selDim)})</th>
                  <th className="num">样本数</th>
                  <th
                    className="num"
                    title="组内中位数与 P25–P75 四分位分布条（悬停查看 10% 缩尾均值与极值）"
                  >
                    组内中位数 (P25–P75)
                  </th>
                  <th className="num">其余对照中位数</th>
                  <th className="num">分层校正差异</th>
                  <th>95% 置信区间森林图 (虚线 = 0)</th>
                  <th
                    className="num"
                    title="未控任务类型与规模前的粗算中位数差及质量护栏告警"
                  >
                    混杂校正与质量护栏
                  </th>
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

                  const ciLo = hasCi ? Number(c.ci_low) : 0;
                  const ciHi = hasCi ? Number(c.ci_high) : 0;
                  const diffVal =
                    c.diff !== null && c.diff !== undefined
                      ? Number(c.diff)
                      : null;

                  // Orientation-aware significance: ONLY highlight green/red when 95% CI excludes 0!
                  const sigExcludesZero = hasCi && (ciLo > 0 || ciHi < 0);
                  const isBetter =
                    sigExcludesZero &&
                    ((higherIsBetter && ciLo > 0) ||
                      (!higherIsBetter && ciHi < 0));
                  const isWorse =
                    sigExcludesZero &&
                    ((higherIsBetter && ciHi < 0) ||
                      (!higherIsBetter && ciLo > 0));

                  const whiskerColor = isBetter
                    ? "#22c55e"
                    : isWorse
                      ? "#ef4444"
                      : "#64748b";
                  const diffTextColor = isBetter
                    ? "#86efac"
                    : isWorse
                      ? "#fca5a5"
                      : "var(--fg-secondary)";

                  const span = ciExtent.max - ciExtent.min || 1;
                  const pctPos = (v: number) =>
                    Math.max(
                      2,
                      Math.min(98, ((v - ciExtent.min) / span) * 100),
                    );
                  const loPct = hasCi ? pctPos(ciLo) : 50;
                  const hiPct = hasCi ? pctPos(ciHi) : 50;
                  const midPct = diffVal !== null ? pctPos(diffVal) : 50;

                  // IQR bar positions
                  const iqrSpan = iqrDomain.max - iqrDomain.min || 1;
                  const iqrPos = (v: unknown) =>
                    Math.max(
                      0,
                      Math.min(
                        100,
                        ((Number(v ?? 0) - iqrDomain.min) / iqrSpan) * 100,
                      ),
                    );
                  const p25Pct = iqrPos(stats.p25);
                  const p50Pct = iqrPos(stats.median);
                  const p75Pct = iqrPos(stats.p75);

                  // Extract any significantly regressed quality guardrails
                  const guardsObj =
                    (c.guardrails as Record<
                      string,
                      Record<string, unknown>
                    >) || {};
                  const regressedGuards = Object.values(guardsObj).filter(
                    (g) => {
                      const gr = String(g.grade ?? "");
                      const dor = Number(g.diff_oriented ?? 0);
                      return (
                        (gr === "strong" || gr === "moderate") && dor < 0
                      );
                    },
                  );

                  const statsTip = `样本 n=${num(stats.n, 0)}，P25 ${fmtLabVal(stats.p25, fmtCode)}，中位数 ${fmtLabVal(stats.median, fmtCode)}，P75 ${fmtLabVal(stats.p75, fmtCode)}，10% 缩尾均值 ${fmtLabVal(stats.winsor_mean, fmtCode)}${
                    c.stratified
                      ? `（已按任务×规模匹配 ${num(c.strata_used, 0)} 层）`
                      : "（样本不足未分层）"
                  }`;

                  return (
                    <tr key={i}>
                      <td>{renderCohortEntity(String(c.label ?? "-"))}</td>
                      <td className="num">{num(c.sessions, 0)}</td>
                      <td className="num" title={statsTip}>
                        <div className="srv-iqr-cell">
                          <span className="tcer-num" style={{ fontWeight: 600 }}>
                            {fmtLabVal(stats.median, fmtCode)}
                          </span>
                          {stats.p25 !== null && stats.p75 !== null && (
                            <div className="srv-iqr-track">
                              <div
                                className="srv-iqr-band"
                                style={{
                                  left: `${p25Pct}%`,
                                  width: `${Math.max(3, p75Pct - p25Pct)}%`,
                                }}
                              />
                              <div
                                className="srv-iqr-med"
                                style={{ left: `calc(${p50Pct}% - 1px)` }}
                              />
                            </div>
                          )}
                        </div>
                      </td>
                      <td className="num">
                        {fmtLabVal(cStats.median, fmtCode)}
                      </td>
                      <td
                        className="num"
                        style={{
                          fontWeight: 650,
                          color: diffTextColor,
                        }}
                      >
                        <div>{fmtSignedLabVal(c.diff, fmtCode)}</div>
                        {c.rel_diff !== null && c.rel_diff !== undefined && (
                          <div
                            style={{
                              fontSize: 10.5,
                              fontWeight: 500,
                              opacity: 0.85,
                            }}
                          >
                            {signedPct(c.rel_diff, 0)}
                          </div>
                        )}
                      </td>
                      <td>
                        {hasCi ? (
                          <div className="srv-forest-cell">
                            <div className="srv-forest-track">
                              <div
                                className="srv-forest-zero"
                                style={{ left: "50%" }}
                              />
                              <div
                                className="srv-forest-whisker"
                                style={{
                                  left: `${loPct}%`,
                                  width: `${Math.max(1.5, hiPct - loPct)}%`,
                                  background: whiskerColor,
                                }}
                              />
                              <div
                                className="srv-forest-cap"
                                style={{
                                  left: `${loPct}%`,
                                  background: whiskerColor,
                                }}
                              />
                              <div
                                className="srv-forest-cap"
                                style={{
                                  left: `${hiPct}%`,
                                  background: whiskerColor,
                                }}
                              />
                              <div
                                className="srv-forest-point"
                                style={{
                                  left: `calc(${midPct}% - 3.5px)`,
                                  background: sigExcludesZero
                                    ? "#ffffff"
                                    : "#94a3b8",
                                }}
                              />
                            </div>
                            <div className="srv-forest-meta">
                              <span>
                                [{fmtLabVal(c.ci_low, fmtCode)},{" "}
                                {fmtLabVal(c.ci_high, fmtCode)}]
                              </span>
                              <span>
                                {c.stratified
                                  ? `${num(c.strata_used, 0)} 层加权`
                                  : "整体对照"}
                              </span>
                            </div>
                          </div>
                        ) : (
                          <span style={{ color: "var(--fg-muted)" }}>-</span>
                        )}
                      </td>
                      <td className="num">
                        <div
                          style={{
                            display: "flex",
                            flexDirection: "column",
                            alignItems: "flex-end",
                            gap: 4,
                          }}
                        >
                          <span
                            className="tcer-num"
                            style={{
                              fontSize: 11.5,
                              color: "var(--fg-secondary)",
                            }}
                          >
                            粗算 {fmtSignedLabVal(c.naive_diff, fmtCode)}
                          </span>
                          {regressedGuards.map((g, gi) => (
                            <Badge
                              key={gi}
                              tone="warn"
                              title={`质量护栏退化：该组 ${String(g.label)} 中位数 ${fmtLabVal(g.median, String(g.fmt ?? "pct"))} vs 对照 ${fmtLabVal(g.contrast_median, String(g.fmt ?? "pct"))}`}
                            >
                              注意：{String(g.label)}偏差
                            </Badge>
                          ))}
                        </div>
                      </td>
                      <td>
                        <Badge
                          tone={
                            grade === "strong"
                              ? isBetter
                                ? "success"
                                : isWorse
                                  ? "danger"
                                  : "native"
                              : grade === "moderate"
                                ? isBetter
                                  ? "native"
                                  : "warn"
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
   5. 会话明细 (Sessions Explorer, Visibility Controls & Forensic Drawer)
   ========================================================================== */

type SessionSortKey = "ts" | "net_loc" | "cost_usd" | "tcer";

function adaptTurnStats(rawTurns: unknown): TurnStat[] {
  if (!Array.isArray(rawTurns)) return [];
  return rawTurns
    .filter((t): t is Record<string, unknown> => Boolean(t && typeof t === "object"))
    .map((t, idx) => ({
      turn: Number(t.turn ?? t.t ?? idx),
      ts: t.ts !== null && t.ts !== undefined ? Number(t.ts) : null,
      input_tokens: Number(t.input_tokens ?? t.in ?? 0),
      cache_write: Number(t.cache_write ?? t.cw ?? 0),
      cache_read: Number(t.cache_read ?? t.cr ?? 0),
      output_tokens: Number(t.output_tokens ?? t.out ?? 0),
      duration_ms:
        t.duration_ms !== null && t.duration_ms !== undefined
          ? Number(t.duration_ms)
          : t.dur !== null && t.dur !== undefined
            ? Number(t.dur)
            : null,
      tool_calls: Number(t.tool_calls ?? t.tc ?? 0),
      errors: Number(t.errors ?? t.err ?? 0),
      model: String(t.model ?? t.m ?? ""),
      user_turn:
        t.user_turn !== null && t.user_turn !== undefined
          ? Number(t.user_turn)
          : t.ut !== null && t.ut !== undefined
            ? Number(t.ut)
            : null,
    }));
}

export function SessionsBoard({
  filters,
  onApplyFilter,
}: {
  filters: GlobalFilters;
  onApplyFilter?: (patch: Partial<GlobalFilters>) => void;
}) {
  const [rows, setRows] = useState<Record<string, unknown>[]>([]);
  const [total, setTotal] = useState(0);
  const [detail, setDetail] = useState<Record<string, unknown> | null>(null);
  const [loading, setLoading] = useState(false);

  const [query, setQuery] = useState("");
  const [srcFilter, setSrcFilter] = useState<string>("all");
  const [visFilter, setVisFilter] = useState<"all" | "public" | "private">(
    "all",
  );
  const [sortKey, setSortKey] = useState<SessionSortKey>("ts");
  const [sortDesc, setSortDesc] = useState(true);
  const reqSeqRef = useRef(0);

  const load = () => {
    const reqId = ++reqSeqRef.current;
    setLoading(true);
    serverApi
      .sessions(filters)
      .then((res) => {
        if (reqSeqRef.current !== reqId) return;
        setRows(res.sessions || []);
        setTotal(res.total || 0);
      })
      .catch((err) => {
        if (reqSeqRef.current !== reqId) return;
        notifyToast(srvErrText(err), "warn");
      })
      .finally(() => {
        if (reqSeqRef.current === reqId) setLoading(false);
      });
  };

  useEffect(() => {
    load();
  }, [filters]);

  const toggleVis = async (id: number, current: string) => {
    try {
      const next = current === "public" ? "private" : "public";
      await serverApi.setVisibility({ id, visibility: next });
      load();
    } catch (err) {
      notifyToast(srvErrText(err), "warn");
    }
  };

  const distinctSources = useMemo(() => {
    const set = new Set<string>();
    for (const r of rows) {
      const s = String(r.source || "claude").toLowerCase();
      if (s) set.add(s);
    }
    return Array.from(set);
  }, [rows]);

  const filteredRows = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = rows.filter((r) => {
      const s = String(r.source || "claude").toLowerCase();
      if (srcFilter !== "all" && s !== srcFilter) return false;
      const vis = String(r.visibility ?? "private");
      if (visFilter !== "all" && vis !== visFilter) return false;
      if (q) {
        const hay = [
          r.title,
          r.project,
          r.person_display ?? r.person,
          r.model,
          r.session_id,
        ]
          .map((x) => String(x ?? "").toLowerCase())
          .join(" ");
        if (!hay.includes(q)) return false;
      }
      return true;
    });

    list.sort((a, b) => {
      const av =
        a[sortKey] !== null && a[sortKey] !== undefined
          ? Number(a[sortKey])
          : -Infinity;
      const bv =
        b[sortKey] !== null && b[sortKey] !== undefined
          ? Number(b[sortKey])
          : -Infinity;
      return sortDesc ? bv - av : av - bv;
    });
    return list;
  }, [rows, query, srcFilter, visFilter, sortKey, sortDesc]);

  const toggleSort = (k: SessionSortKey) => {
    if (sortKey === k) setSortDesc((d) => !d);
    else {
      setSortKey(k);
      setSortDesc(true);
    }
  };
  const sortArrow = (k: SessionSortKey) =>
    sortKey === k ? (sortDesc ? " ▾" : " ▴") : "";

  const detailRaw =
    detail && typeof detail.raw === "object" && detail.raw !== null
      ? (detail.raw as Record<string, unknown>)
      : detail;
  const detailConversation = (detailRaw?.conversation ??
    detailRaw?.transcript ??
    detail?.conversation ??
    []) as Record<string, unknown>[];
  const detailTurns = useMemo(
    () => adaptTurnStats(detailRaw?.turn_stats),
    [detailRaw],
  );

  const dCr = Math.max(0, Number(detailRaw?.cache_read_tokens ?? 0));
  const dCw = Math.max(0, Number(detailRaw?.cache_write_tokens ?? 0));
  const dIn = Math.max(0, Number(detailRaw?.input_tokens ?? 0));
  const dOut = Math.max(0, Number(detailRaw?.output_tokens ?? 0));
  const dSegSum = dCr + dCw + dIn + dOut;

  return (
    <div className="srv-stack">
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
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 10,
            flexWrap: "wrap",
          }}
        >
          <strong className="tcer-num">
            可见会话明细 ({filteredRows.length} / {total})
          </strong>

          <div style={{ position: "relative", display: "inline-flex", alignItems: "center" }}>
            <Search
              size={13}
              style={{
                position: "absolute",
                left: 9,
                color: "var(--fg-muted)",
                pointerEvents: "none",
              }}
            />
            <input
              className="input"
              style={{ paddingLeft: 28, width: 220, height: 30 }}
              placeholder="搜索标题、项目、成员、模型…"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
          </div>

          <div className="pill-strip">
            {(
              [
                { id: "all", label: "全部可见性" },
                { id: "public", label: "团队公开" },
                { id: "private", label: "本人私有" },
              ] as const
            ).map((v) => (
              <button
                key={v.id}
                type="button"
                className={`pill-btn ${visFilter === v.id ? "active" : ""}`}
                onClick={() => setVisFilter(v.id)}
              >
                {v.label}
              </button>
            ))}
          </div>

          {distinctSources.length > 1 && (
            <div className="pill-strip">
              <button
                type="button"
                className={`pill-btn ${srcFilter === "all" ? "active" : ""}`}
                onClick={() => setSrcFilter("all")}
              >
                全源
              </button>
              {distinctSources.map((s) => (
                <button
                  key={s}
                  type="button"
                  className={`pill-btn ${srcFilter === s ? "active" : ""}`}
                  style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
                  onClick={() => setSrcFilter(s)}
                >
                  {LEGACY_SOURCE_META[s] ? null : (
                    <SourceIcon source={s} size={12} />
                  )}
                  <span>{LEGACY_SOURCE_META[s]?.label ?? s}</span>
                </button>
              ))}
            </div>
          )}
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <span
            className="srv-info-hint"
            title="默认上传为本人私有（仅上传者本人可打开详情与对话记录），本人可随时切换单条或整项目公开/私有；完整兼容历史数据源记录展示"
          >
            <Info size={11} />
            默认私有隔离
          </span>
          <button type="button" className="btn btn-sm" onClick={load}>
            {loading ? "刷新中…" : "刷新"}
          </button>
        </div>
      </div>

      <div className="data-table-wrap">
        <table className="data-table">
          <thead>
            <tr>
              <th
                className="srv-th-sort"
                onClick={() => toggleSort("ts")}
              >
                时间{sortArrow("ts")}
              </th>
              <th>来源</th>
              <th>项目</th>
              <th>成员</th>
              <th>主力模型</th>
              <th>会话标题</th>
              <th
                className="num srv-th-sort"
                onClick={() => toggleSort("net_loc")}
              >
                净增行{sortArrow("net_loc")}
              </th>
              <th
                className="num srv-th-sort"
                onClick={() => toggleSort("cost_usd")}
              >
                成本{sortArrow("cost_usd")}
              </th>
              <th
                className="num srv-th-sort"
                onClick={() => toggleSort("tcer")}
              >
                TCER{sortArrow("tcer")}
              </th>
              <th>可见性</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            {filteredRows.map((r) => {
              const id = Number(r.id);
              const vis = String(r.visibility ?? "private");
              const canView = Boolean(
                r.can_view || r.is_owner || vis === "public",
              );
              const isOwner = Boolean(r.is_owner);
              const tsRaw = Number(r.ts ?? r.started_at ?? r.uploaded_at ?? 0);
              const tsMs = tsRaw > 1e11 ? tsRaw : tsRaw * 1000;
              const pName = String(r.project ?? "-");
              const personName = String(r.person_display ?? r.person ?? "-");
              return (
                <tr key={id}>
                  <td
                    className="tcer-num"
                    style={{ fontSize: 11.5, whiteSpace: "nowrap" }}
                  >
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
                    <ServerSourceChip source={String(r.source || "claude")} />
                  </td>
                  <td>
                    <button
                      type="button"
                      className="srv-entity-btn"
                      onClick={() => onApplyFilter?.({ projects: [pName] })}
                    >
                      {pName}
                    </button>
                  </td>
                  <td>
                    <button
                      type="button"
                      className="srv-entity-btn"
                      style={{ fontWeight: 500 }}
                      onClick={() =>
                        onApplyFilter?.({ persons: [personName] })
                      }
                    >
                      {personName}
                    </button>
                  </td>
                  <td>
                    <ServerModelCell
                      display={r.model}
                      rawModel={r.raw_model}
                      compact
                    />
                  </td>
                  <td style={{ maxWidth: 260 }}>
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        gap: 6,
                      }}
                    >
                      <span
                        style={{
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                        title={String(r.title ?? r.session_id ?? "-")}
                      >
                        {String(r.title ?? r.session_id ?? "-")}
                      </span>
                      {Boolean(r.aggregate_only) && (
                        <Badge tone="neutral">仅汇总</Badge>
                      )}
                      {Boolean(r.has_transcript) && (
                        <Badge tone="orch">含对话</Badge>
                      )}
                    </div>
                  </td>
                  <td className="num">{num(r.net_loc, 0)}</td>
                  <td className="num metric-val-cost">{money(r.cost_usd)}</td>
                  <td className="num metric-val-compound">{num(r.tcer, 2)}</td>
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
                          className="btn btn-xs"
                          onClick={async () => {
                            try {
                              const d = await serverApi.sessionDetail(id);
                              setDetail(d);
                            } catch (err) {
                              notifyToast(srvErrText(err), "warn");
                            }
                          }}
                        >
                          详情
                        </button>
                      )}
                      {isOwner && (
                        <button
                          type="button"
                          className="btn btn-xs"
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
            "会话取证详情",
        )}
        onClose={() => setDetail(null)}
      >
        {detail && (
          <div className="srv-stack">
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 10,
                flexWrap: "wrap",
              }}
            >
              <ServerSourceChip
                source={String(detail.source ?? detailRaw?.source ?? "claude")}
              />
              <ServerModelCell
                display={detail.model ?? detailRaw?.models_label}
                rawModel={detailRaw?.model ?? detail.model}
              />
              <Badge tone="neutral">
                成员：{String(detail.person ?? detailRaw?.person ?? "-")}
              </Badge>
              <Badge
                tone={detail.visibility === "public" ? "success" : "neutral"}
              >
                {detail.visibility === "public" ? "团队公开" : "本人私有"}
              </Badge>
            </div>

            <div className="kpi-grid">
              <KpiCard
                label="所属项目"
                value={String(detail.project ?? detailRaw?.project ?? "-")}
              />
              <KpiCard
                label="计费成本"
                value={money(detail.cost_usd ?? detailRaw?.cost_usd)}
              />
              <KpiCard
                label="净增代码行"
                value={num(detail.net_loc ?? detailRaw?.net_loc, 0)}
              />
              <KpiCard
                label="TCER"
                value={num(detail.tcer ?? detailRaw?.tcer, 2)}
                compound
              />
              <KpiCard
                label="缓存命中率"
                value={pct(detailRaw?.chr)}
              />
              <KpiCard
                label="自返工率"
                value={pct(detailRaw?.churn_ratio)}
              />
            </div>

            {dSegSum > 0 && (
              <div className="card">
                <div
                  style={{
                    fontSize: 12,
                    fontWeight: 600,
                    marginBottom: 8,
                    display: "flex",
                    justifyContent: "space-between",
                  }}
                >
                  <span>会话 Token 构成</span>
                  <span className="tcer-num" style={{ color: "var(--fg-secondary)" }}>
                    合计 {compactTelemetryNum(dSegSum)}
                  </span>
                </div>
                <div className="token-comp-bar">
                  {dCr > 0 && (
                    <div
                      style={{
                        width: `${(dCr / dSegSum) * 100}%`,
                        background: "#10b981",
                      }}
                    />
                  )}
                  {dCw > 0 && (
                    <div
                      style={{
                        width: `${(dCw / dSegSum) * 100}%`,
                        background: "#f59e0b",
                      }}
                    />
                  )}
                  {dIn > 0 && (
                    <div
                      style={{
                        width: `${(dIn / dSegSum) * 100}%`,
                        background: "#3b82f6",
                      }}
                    />
                  )}
                  {dOut > 0 && (
                    <div
                      style={{
                        width: `${(dOut / dSegSum) * 100}%`,
                        background: "#38bdf8",
                      }}
                    />
                  )}
                </div>
                <div className="token-comp-legend tcer-num">
                  <span className="token-comp-item">
                    <i style={{ background: "#10b981" }} />
                    缓存读 <strong>{compactTelemetryNum(dCr)}</strong>
                  </span>
                  <span className="token-comp-item">
                    <i style={{ background: "#f59e0b" }} />
                    缓存写 <strong>{compactTelemetryNum(dCw)}</strong>
                  </span>
                  <span className="token-comp-item">
                    <i style={{ background: "#3b82f6" }} />
                    输入 <strong>{compactTelemetryNum(dIn)}</strong>
                  </span>
                  <span className="token-comp-item">
                    <i style={{ background: "#38bdf8" }} />
                    输出 <strong>{compactTelemetryNum(dOut)}</strong>
                  </span>
                </div>
              </div>
            )}

            {detailTurns.length > 0 && (
              <TurnTimelineChart turns={detailTurns} />
            )}

            {Array.isArray(detailConversation) &&
            detailConversation.length > 0 ? (
              <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                {detailConversation.map((msg, idx) => {
                  const mType = String(msg.type ?? "");
                  const role = String(msg.role ?? "");
                  const textBody = String(msg.text ?? msg.content ?? "").trim();
                  const toolName = String(
                    msg.name ?? msg.tool_call ?? "",
                  ).trim();
                  const isToolResult = mType === "tool_result";
                  const isToolUse =
                    mType === "tool_use" ||
                    (!isToolResult && Boolean(toolName) && !textBody);

                  const inputObj =
                    msg.input && typeof msg.input === "object"
                      ? (msg.input as Record<string, unknown>)
                      : msg.tool_args && typeof msg.tool_args === "object"
                        ? (msg.tool_args as Record<string, unknown>)
                        : null;
                  const toolTarget = inputObj
                    ? String(
                        inputObj.file_path ??
                          inputObj.path ??
                          inputObj.command ??
                          inputObj.pattern ??
                          "",
                      )
                    : "";

                  if (isToolUse) {
                    return (
                      <div key={idx} className="srv-turn-card srv-turn-tool">
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 8,
                            fontSize: 12,
                            color: "var(--fg-secondary)",
                            flexWrap: "wrap",
                          }}
                        >
                          <Badge tone="neutral">工具调用</Badge>
                          <strong className="tcer-mono">
                            {toolName || "Tool"}
                          </strong>
                          {toolTarget && (
                            <span
                              className="tcer-mono"
                              style={{
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                                maxWidth: "100%",
                              }}
                            >
                              {toolTarget}
                            </span>
                          )}
                        </div>
                      </div>
                    );
                  }

                  if (isToolResult) {
                    return (
                      <div key={idx} className="srv-turn-card srv-turn-tool">
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 8,
                            fontSize: 11.5,
                            color: "var(--fg-muted)",
                          }}
                        >
                          <Badge
                            tone={Boolean(msg.is_error) ? "danger" : "neutral"}
                          >
                            {Boolean(msg.is_error) ? "工具报错" : "工具返回"}
                          </Badge>
                          {textBody && (
                            <span
                              className="tcer-mono"
                              style={{
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                                whiteSpace: "nowrap",
                              }}
                            >
                              {textBody.slice(0, 140)}
                            </span>
                          )}
                        </div>
                      </div>
                    );
                  }

                  const isUser = role === "user";
                  return (
                    <div
                      key={idx}
                      className={`srv-turn-card ${
                        isUser ? "srv-turn-user" : ""
                      }`}
                    >
                      <div
                        style={{
                          fontSize: 11.5,
                          fontWeight: 600,
                          marginBottom: 4,
                          color: isUser ? "#93c5fd" : "var(--fg-secondary)",
                        }}
                      >
                        {isUser ? "用户提问" : "AI 回复"}
                      </div>
                      <MarkdownBlock text={textBody} />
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

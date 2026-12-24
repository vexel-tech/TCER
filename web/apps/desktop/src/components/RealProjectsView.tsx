import React, { useEffect, useState } from "react";
import {
  EmptyState,
  KpiCard,
  PlaneBadge,
  SourceBadge,
  type RealProjectSummaryRow,
} from "@tcer/ui";
import { desktopApi, triggerBrowserDownload } from "../ipc";

function fmtTok(n: number): string {
  if (Math.abs(n) >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (Math.abs(n) >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return String(n);
}

function formatWorkspaceLabel(display: string, key: string): {
  title: string;
  subtitle: string | null;
} {
  const parts = display.split(/[/\\]/).filter(Boolean);
  const title = parts[parts.length - 1] || display;
  const rawPath = key || display;
  if (rawPath === title) {
    return { title, subtitle: null };
  }
  const segs = rawPath.split(/[/\\]/).filter(Boolean);
  const short =
    segs.length > 3 ? `…/${segs.slice(-3).join("/")}` : rawPath;
  return { title, subtitle: short };
}

export function RealProjectsView({
  since,
  until,
}: {
  since: string;
  until: string;
}) {
  const [rows, setRows] = useState<RealProjectSummaryRow[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [expandedKey, setExpandedKey] = useState<string | null>(null);
  const [search, setSearch] = useState("");

  const runScan = (isCancelled?: () => boolean) => {
    setLoading(true);
    setError(null);
    desktopApi
      .scanRealProjects(since || undefined, until || undefined)
      .then((res) => {
        if (!isCancelled?.()) {
          setRows(res);
          setError(null);
        }
      })
      .catch((err) => {
        const msg = String(err);
        if (isCancelled?.() || msg.includes("cancelled")) return;
        setError(msg);
      })
      .finally(() => {
        if (!isCancelled?.()) setLoading(false);
      });
  };

  useEffect(() => {
    let cancelled = false;
    runScan(() => cancelled);
    return () => {
      cancelled = true;
    };
  }, [since, until]);

  const filtered = rows.filter((r) => {
    const q = search.trim().toLowerCase();
    if (!q) return true;
    return (
      r.display.toLowerCase().includes(q) ||
      r.key.toLowerCase().includes(q) ||
      r.refs.some((x) => x.label.toLowerCase().includes(q))
    );
  });

  const totalCost = filtered.reduce((acc, r) => acc + r.totals.cost, 0);
  const totalTok = filtered.reduce((acc, r) => acc + r.totals.tokens, 0);
  const totalNet = filtered.reduce((acc, r) => acc + r.totals.net, 0);
  const totalTasks = filtered.reduce((acc, r) => acc + r.totals.tasks, 0);
  const totalExecs = filtered.reduce((acc, r) => acc + r.totals.executions, 0);
  const totalDedupeTok = filtered.reduce(
    (acc, r) => acc + r.totals.dedupe_tokens,
    0,
  );

  const handleExportHtml = async () => {
    try {
      const overviewRows = filtered.map((r) => ({
        source: r.refs.map((x) => x.source).join("+"),
        name: r.display,
        sessions: r.totals.tasks,
        tokens: r.totals.tokens,
        cost: r.totals.cost,
        net: r.totals.net,
        tcer: r.totals.tcer,
        cpe: r.totals.cpe,
        chr: r.totals.chr,
      }));
      const res = await desktopApi.exportReport({
        kind: "overview",
        format: "html",
        overviewRows,
      });
      triggerBrowserDownload(res.filename, res.mime_type, res.content);
    } catch (err) {
      setError(String(err));
    }
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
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
          style={{ display: "flex", alignItems: "center", gap: 8 }}
          title="按工作区目录合并各工具会话数据，自动扣除编排流与原生执行器的跨源重叠，比率按 Σ分子 / Σ分母 重算"
        >
          <h2 style={{ margin: 0, fontSize: 15 }}>项目聚合</h2>
          <span className="wb-pane-count tcer-num">{filtered.length}</span>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <input
            type="search"
            className="input"
            placeholder="搜工作区…"
            style={{ width: 180, padding: "4.5px 9px" }}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
          <button
            type="button"
            className="btn btn-sm"
            disabled={loading}
            onClick={() => runScan()}
          >
            {loading ? "扫描中…" : "刷新"}
          </button>
          <button
            type="button"
            className="btn btn-sm btn-primary"
            disabled={filtered.length === 0}
            title="导出跨源去重 HTML 汇总报告"
            onClick={handleExportHtml}
          >
            导出 HTML
          </button>
        </div>
      </div>

      {error && (
        <div
          className="card"
          style={{
            borderColor: "rgba(239,68,68,0.4)",
            color: "#fca5a5",
          }}
        >
          扫描提示：{error}
        </div>
      )}

      <div className="kpi-grid">
        <KpiCard
          label="活跃项目"
          value={String(filtered.length)}
          tip={`跨源合并后共 ${filtered.length} 个活跃项目（任务 ${totalTasks}，执行会话 ${totalExecs}）`}
          sub={`${totalTasks} 任务 / ${totalExecs} 会话`}
        />
        <KpiCard
          label="去重总成本"
          value={`$${totalCost.toFixed(2)}`}
          tip="合并各工具会话并扣除编排流与原生执行器的跨源重叠成本"
          sub={
            totalDedupeTok > 0
              ? `已扣重叠 ${fmtTok(totalDedupeTok)}`
              : undefined
          }
        />
        <KpiCard
          label="去重总 Token"
          value={fmtTok(totalTok)}
          tip="合并所有原生源与 T3 未重叠部分的计费 Token 总量"
        />
        <KpiCard
          label="去重净增行"
          value={totalNet.toLocaleString()}
          tip="跨源合并去重后的净增代码与文档行数"
          sub={
            totalNet > 0 && totalCost > 0
              ? `$${(totalCost / (totalNet / 1000)).toFixed(2)} / 千行`
              : undefined
          }
        />
      </div>

      {loading && rows.length === 0 ? (
        <div className="card" style={{ padding: 32, textAlign: "center" }}>
          正在扫描本地项目…
        </div>
      ) : filtered.length === 0 ? (
        <EmptyState title="未发现非空本地项目" />
      ) : (
        <div className="data-table-wrap">
          <table className="data-table">
            <thead>
              <tr>
                <th>项目目录</th>
                <th>涉及工具</th>
                <th className="num">任务 / 会话</th>
                <th className="num">原生源成本</th>
                <th className="num">重叠扣减</th>
                <th className="num">去重总成本</th>
                <th className="num">去重总 Token</th>
                <th className="num">去重净增行</th>
                <th className="num">TCER</th>
                <th className="num">千行成本</th>
              </tr>
            </thead>
            <tbody>
              {filtered.map((row) => {
                const isExp = expandedKey === row.key;
                const ws = formatWorkspaceLabel(row.display, row.key);
                return (
                  <React.Fragment key={row.key}>
                    <tr
                      style={{ cursor: "pointer" }}
                      title={row.key}
                      onClick={() =>
                        setExpandedKey(isExp ? null : row.key)
                      }
                    >
                      <td>
                        <div style={{ fontWeight: 650 }}>
                          {isExp ? "▾ " : "▸ "}
                          {ws.title}
                        </div>
                        {ws.subtitle && (
                          <div
                            className="tcer-mono"
                            style={{ fontSize: 11, color: "var(--fg-muted)" }}
                          >
                            {ws.subtitle}
                          </div>
                        )}
                      </td>
                      <td style={{ maxWidth: 200 }}>
                        <div style={{ display: "flex", gap: 4, flexWrap: "wrap" }}>
                          {row.refs.map((rf, i) => (
                            <SourceBadge
                              key={`${rf.source}-${i}`}
                              source={rf.source}
                              iconKey={
                                rf.source === "claude" && rf.label.includes("(")
                                  ? "ccswitch"
                                  : undefined
                              }
                              label={rf.label}
                              iconOnly
                            />
                          ))}
                        </div>
                      </td>
                      <td className="num">
                        {row.totals.tasks} / {row.totals.executions}
                      </td>
                      <td className="num">
                        ${row.native_totals.cost.toFixed(2)}
                      </td>
                      <td className="num">
                        {row.orchestration.dedupe_tokens > 0 ? (
                          <span style={{ color: "#67e8f9" }}>
                            -${row.orchestration.dedupe_cost.toFixed(2)} (
                            {fmtTok(row.orchestration.dedupe_tokens)})
                          </span>
                        ) : (
                          "-"
                        )}
                      </td>
                      <td
                        className="num"
                        style={{ fontWeight: 650, color: "var(--metric-cost)" }}
                      >
                        ${row.totals.cost.toFixed(2)}
                      </td>
                      <td className="num">{fmtTok(row.totals.tokens)}</td>
                      <td className="num">{row.totals.net.toLocaleString()}</td>
                      <td className="num">
                        {row.totals.tcer !== null
                          ? row.totals.tcer.toFixed(2)
                          : "-"}
                      </td>
                      <td className="num">
                        {row.totals.cpe !== null
                          ? `$${row.totals.cpe.toFixed(2)}`
                          : "-"}
                      </td>
                    </tr>

                    {isExp && (
                      <tr>
                        <td
                          colSpan={10}
                          style={{
                            background: "rgba(11, 13, 18, 0.65)",
                            padding: "12px 18px",
                          }}
                        >
                          <div
                            style={{
                              display: "grid",
                              gridTemplateColumns:
                                "repeat(auto-fit, minmax(260px, 1fr))",
                              gap: 10,
                              marginBottom: 12,
                            }}
                          >
                            <div className="card">
                              <div style={{ marginBottom: 6 }}>
                                <PlaneBadge plane="native_harness" />
                              </div>
                              <div
                                className="tcer-num"
                                style={{
                                  fontSize: 12.5,
                                  display: "flex",
                                  gap: 14,
                                  flexWrap: "wrap",
                                }}
                              >
                                <span>会话 {row.native_totals.n}</span>
                                <span>Token {fmtTok(row.native_totals.tokens)}</span>
                                <span>成本 ${row.native_totals.cost.toFixed(2)}</span>
                                <span>净增 {row.native_totals.net} 行</span>
                              </div>
                            </div>
                            <div className="card">
                              <div style={{ marginBottom: 6 }}>
                                <PlaneBadge plane="orchestration_flow" />
                              </div>
                              <div
                                className="tcer-num"
                                style={{
                                  fontSize: 12.5,
                                  display: "flex",
                                  gap: 14,
                                  flexWrap: "wrap",
                                }}
                              >
                                <span>T3 任务 {row.orchestration.t3_tasks}</span>
                                <span>原始 {fmtTok(row.orchestration.raw_tokens)}</span>
                                <span>扣减 {fmtTok(row.orchestration.dedupe_tokens)}</span>
                                <span>未重叠 {fmtTok(row.orchestration.residual_tokens)}</span>
                              </div>
                            </div>
                          </div>

                          <table className="data-table" style={{ fontSize: 12 }}>
                            <thead>
                              <tr>
                                <th>子来源卡片</th>
                                <th>所属平面</th>
                                <th className="num">会话 / 工作流</th>
                                <th className="num">提问数</th>
                                <th className="num">Token</th>
                                <th className="num">成本</th>
                                <th className="num">净增行</th>
                                <th className="num">TCER</th>
                              </tr>
                            </thead>
                            <tbody>
                              {row.refs.map((rf, idx) => (
                                <tr key={`${rf.source}-${idx}`}>
                                  <td>
                                    <SourceBadge source={rf.source} />{" "}
                                    <span style={{ marginLeft: 6 }}>
                                      {rf.label}
                                    </span>
                                  </td>
                                  <td>
                                    <PlaneBadge plane={rf.plane} />
                                  </td>
                                  <td className="num">{rf.n}</td>
                                  <td className="num">{rf.user_msgs}</td>
                                  <td className="num">{fmtTok(rf.tokens)}</td>
                                  <td className="num" style={{ color: "var(--metric-cost)" }}>
                                    ${rf.cost.toFixed(2)}
                                  </td>
                                  <td className="num">{rf.net}</td>
                                  <td className="num">
                                    {rf.tcer !== null ? rf.tcer.toFixed(2) : "-"}
                                  </td>
                                </tr>
                              ))}
                            </tbody>
                          </table>
                        </td>
                      </tr>
                    )}
                  </React.Fragment>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

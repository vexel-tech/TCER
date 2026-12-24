import React, { useEffect, useState } from "react";
import {
  Badge,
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

  const load = () => {
    setLoading(true);
    setError(null);
    desktopApi
      .scanRealProjects(since || undefined, until || undefined)
      .then((res) => setRows(res))
      .catch((err) => setError(String(err)))
      .finally(() => setLoading(false));
  };

  useEffect(() => {
    load();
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
        <div>
          <h2 style={{ margin: 0, fontSize: 16 }}>
            项目聚合总览（双平面去重合并账本）
          </h2>
          <div style={{ fontSize: 12, color: "var(--fg-secondary)", marginTop: 3 }}>
            按规范化工作区路径聚合全部非空数据源：分别列示「原生执行物理总计」、「编排流控制覆盖与重叠扣除」以及「去重后真实项目总计」（比率一律按{" "}
            <code>Σ分子 / Σ分母</code> 重算）。
          </div>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <input
            type="search"
            className="input"
            placeholder="过滤工作区或来源…"
            style={{ width: 210 }}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
          <button
            type="button"
            className="btn"
            disabled={loading}
            onClick={load}
          >
            {loading ? "扫描中…" : "重新扫描"}
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={filtered.length === 0}
            onClick={handleExportHtml}
          >
            导出跨源 HTML 总览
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
          扫描出错：{error}
        </div>
      )}

      <div className="kpi-grid">
        <KpiCard
          label="活跃工程项目"
          value={String(filtered.length)}
          sub={`任务数 ${totalTasks} · 执行体数 ${totalExecs}`}
        />
        <KpiCard
          label="去重后总成本"
          value={`$${totalCost.toFixed(2)}`}
          sub={`已扣除跨源重叠 ${fmtTok(totalDedupeTok)} tok`}
        />
        <KpiCard
          label="去重后总 Token"
          value={fmtTok(totalTok)}
          sub="六大原生源 ∪ T3 未覆盖残差"
        />
        <KpiCard
          label="去重后总净增行数"
          value={totalNet.toLocaleString()}
          sub={
            totalNet > 0 && totalCost > 0
              ? `综合每行成本 $${(totalCost / totalNet).toFixed(4)}`
              : "-"
          }
        />
      </div>

      {loading && rows.length === 0 ? (
        <div className="card" style={{ padding: 32, textAlign: "center" }}>
          正在并行扫描本地六大原生执行源与 T3 编排流并进行跨平面对账…
        </div>
      ) : filtered.length === 0 ? (
        <EmptyState
          title="当前区间未发现非空本地项目"
          description="请确认本机存在 Claude Code、Codex、OpenCode、Oh My Pi、Pi、Antigravity 或 T3 Code 的本地会话数据。"
        />
      ) : (
        <div className="data-table-wrap">
          <table className="data-table">
            <thead>
              <tr>
                <th>工程工作区</th>
                <th>涉及来源</th>
                <th className="num">任务 / 执行体</th>
                <th className="num">原生平面成本</th>
                <th className="num">编排流重叠扣除</th>
                <th className="num">去重总成本</th>
                <th className="num">去重总 Token</th>
                <th className="num">去重净增行</th>
                <th className="num">TCER</th>
                <th className="num">每行成本</th>
              </tr>
            </thead>
            <tbody>
              {filtered.map((row) => {
                const isExp = expandedKey === row.key;
                return (
                  <React.Fragment key={row.key}>
                    <tr
                      style={{ cursor: "pointer" }}
                      onClick={() =>
                        setExpandedKey(isExp ? null : row.key)
                      }
                    >
                      <td>
                        <div style={{ fontWeight: 600 }}>
                          {isExp ? "▾ " : "▸ "}
                          {row.display}
                        </div>
                        <div
                          className="tcer-mono"
                          style={{ fontSize: 11, color: "var(--fg-muted)" }}
                        >
                          {row.key}
                        </div>
                      </td>
                      <td>
                        <div style={{ display: "flex", gap: 4, flexWrap: "wrap" }}>
                          {row.refs.map((rf, i) => (
                            <SourceBadge
                              key={`${rf.source}-${i}`}
                              source={rf.source}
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
                          <span style={{ color: "#c4b5fd" }}>
                            -${row.orchestration.dedupe_cost.toFixed(2)} (
                            {fmtTok(row.orchestration.dedupe_tokens)})
                          </span>
                        ) : (
                          "-"
                        )}
                      </td>
                      <td className="num" style={{ fontWeight: 600 }}>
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
                          ? `$${row.totals.cpe.toFixed(4)}`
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
                              <div className="tcer-num" style={{ fontSize: 12.5 }}>
                                会话 {row.native_totals.n} · Token{" "}
                                {fmtTok(row.native_totals.tokens)} · 成本 $
                                {row.native_totals.cost.toFixed(2)} · 净增{" "}
                                {row.native_totals.net} 行
                              </div>
                            </div>
                            <div className="card">
                              <div style={{ marginBottom: 6 }}>
                                <PlaneBadge plane="orchestration_flow" />
                              </div>
                              <div className="tcer-num" style={{ fontSize: 12.5 }}>
                                T3 任务 {row.orchestration.t3_tasks} · 原始{" "}
                                {fmtTok(row.orchestration.raw_tokens)} · 重叠扣除{" "}
                                {fmtTok(row.orchestration.dedupe_tokens)} · 独占残差{" "}
                                {fmtTok(row.orchestration.residual_tokens)}
                              </div>
                            </div>
                          </div>

                          <table className="data-table" style={{ fontSize: 12 }}>
                            <thead>
                              <tr>
                                <th>子来源卡片</th>
                                <th>平面</th>
                                <th className="num">会话/工作流</th>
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
                                  <td className="num">${rf.cost.toFixed(2)}</td>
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

import React, { useEffect, useMemo, useState } from "react";
import {
  ArrowDown,
  ArrowUp,
  Calendar,
  ChevronDown,
  ChevronRight,
  Layers,
  RefreshCw,
  X,
} from "lucide-react";
import {
  Badge,
  EmptyState,
  KpiCard,
  PlaneBadge,
  SegmentedTabs,
  SourceBadge,
  SourceIcon,
  prettifyHomePath,
  sourceDisplayName,
  type RealProjectRefRow,
  type RealProjectSummaryRow,
} from "@tcer/ui";
import { desktopApi, triggerBrowserDownload } from "../ipc";

type SortField =
  | "cost"
  | "tokens"
  | "net"
  | "tcer"
  | "sessions"
  | "native_cost"
  | "dedupe"
  | "cpe";

type ParetoMetric = "cost" | "net" | "tokens";

type ExtendedTotals = RealProjectSummaryRow["totals"] & {
  cache_read_tokens?: number;
  total_input_tokens?: number;
};

const SOURCE_SEGMENT_COLORS: Record<string, string> = {
  claude: "#e07a5f",
  ccswitch: "#38bdf8",
  codex: "#10b981",
  antigravity: "#3b82f6",
  opencode: "#94a3b8",
  omp: "#f59e0b",
  pi: "#34d399",
  t3: "#06b6d4",
};

function fmtTok(n: number): string {
  if (Math.abs(n) >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (Math.abs(n) >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return String(Math.round(n));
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
  const homed = prettifyHomePath(rawPath);
  if (homed.startsWith("~/")) {
    return { title, subtitle: homed };
  }
  const segs = homed.split(/[/\\]/).filter(Boolean);
  const short = segs.length > 3 ? `…/${segs.slice(-3).join("/")}` : homed;
  return { title, subtitle: short };
}

function isCustomClaudeRef(rf: {
  source: string;
  sub?: string;
  label?: string;
}): boolean {
  if (rf.source !== "claude") return false;
  const sub = (rf.sub || "").trim();
  if (
    sub &&
    sub !== ".claude" &&
    !sub.startsWith("-") &&
    !sub.includes("/") &&
    !sub.includes("\\") &&
    !/^[A-Za-z]:/.test(sub)
  ) {
    return true;
  }
  const lbl = rf.label || "";
  if (
    (lbl.includes("（") || lbl.includes("(")) &&
    !lbl.includes("（.claude）") &&
    !lbl.includes("(.claude)")
  ) {
    return true;
  }
  return false;
}

function resolveRefDisplay(
  rf: RealProjectRefRow,
  claudeCountInRow: number,
): {
  iconKey?: string;
  badgeLabel: string;
  rootHint: string | null;
  color: string;
} {
  const customClaude = isCustomClaudeRef(rf);
  if (customClaude) {
    const cleanSub = (rf.sub || "").trim();
    const suffix = cleanSub ? ` (${cleanSub})` : " (自定义配置根)";
    return {
      iconKey: "ccswitch",
      badgeLabel: `Claude Code${suffix}`,
      rootHint: null,
      color: SOURCE_SEGMENT_COLORS.ccswitch,
    };
  }
  const baseLabel = sourceDisplayName(rf.source);
  const rootHint =
    rf.source === "claude" && claudeCountInRow > 1 && rf.sub
      ? rf.sub
      : null;
  return {
    iconKey: undefined,
    badgeLabel: baseLabel,
    rootHint,
    color: SOURCE_SEGMENT_COLORS[rf.source] || "#60a5fa",
  };
}

export function RealProjectsView({
  since,
  until,
  onOpenProject,
  onClearDateFilter,
}: {
  since: string;
  until: string;
  onOpenProject?: (source: string, keyOrCwd: string) => void;
  onClearDateFilter?: () => void;
}) {
  const [rows, setRows] = useState<RealProjectSummaryRow[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [expandedKey, setExpandedKey] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const [sortBy, setSortBy] = useState<SortField>("cost");
  const [sortDir, setSortDir] = useState<"desc" | "asc">("desc");
  const [paretoMetric, setParetoMetric] = useState<ParetoMetric>("cost");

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

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return rows;
    return rows.filter(
      (r) =>
        r.display.toLowerCase().includes(q) ||
        r.key.toLowerCase().includes(q) ||
        r.refs.some(
          (x) =>
            x.label.toLowerCase().includes(q) ||
            sourceDisplayName(x.source).toLowerCase().includes(q) ||
            (x.sub || "").toLowerCase().includes(q),
        ),
    );
  }, [rows, search]);

  const sortedRows = useMemo(() => {
    const getVal = (r: RealProjectSummaryRow): number | null => {
      switch (sortBy) {
        case "cost":
          return r.totals.cost;
        case "tokens":
          return r.totals.tokens;
        case "net":
          return r.totals.net;
        case "tcer":
          return r.totals.tcer;
        case "sessions":
          return r.totals.executions || r.totals.tasks;
        case "native_cost":
          return r.native_totals.cost;
        case "dedupe":
          return r.orchestration.dedupe_cost;
        case "cpe":
          return r.totals.cpe;
        default:
          return r.totals.cost;
      }
    };
    return [...filtered].sort((a, b) => {
      const va = getVal(a);
      const vb = getVal(b);
      if (va === null && vb === null) return a.display.localeCompare(b.display);
      if (va === null) return 1;
      if (vb === null) return -1;
      const diff = sortDir === "desc" ? vb - va : va - vb;
      return diff !== 0 ? diff : a.display.localeCompare(b.display);
    });
  }, [filtered, sortBy, sortDir]);

  const toggleSort = (field: SortField) => {
    if (sortBy === field) {
      setSortDir((prev) => (prev === "desc" ? "asc" : "desc"));
    } else {
      setSortBy(field);
      setSortDir("desc");
    }
  };

  // Simpson-safe portfolio aggregations (Σ numerator ÷ Σ denominator)
  const portfolio = useMemo(() => {
    let totalCost = 0;
    let totalTok = 0;
    let totalNet = 0;
    let totalTasks = 0;
    let totalExecs = 0;

    let nativeCost = 0;
    let nativeTok = 0;
    let nativeNet = 0;
    let nativeSessions = 0;

    let orchRawCost = 0;
    let orchRawTok = 0;
    let orchRawNet = 0;
    let orchTasks = 0;
    let orchResidualCost = 0;
    let orchResidualTok = 0;

    let dedupeCost = 0;
    let dedupeTok = 0;
    let dedupeLoc = 0;
    let conflictTok = 0;

    let sumCacheRead = 0;
    let sumTotalInput = 0;
    let exactChrCount = 0;

    for (const r of filtered) {
      totalCost += r.totals.cost;
      totalTok += r.totals.tokens;
      totalNet += r.totals.net;
      totalTasks += r.totals.tasks;
      totalExecs += r.totals.executions;

      nativeCost += r.native_totals.cost;
      nativeTok += r.native_totals.tokens;
      nativeNet += r.native_totals.net;
      nativeSessions += r.native_totals.n;

      orchRawCost += r.orchestration.raw_cost;
      orchRawTok += r.orchestration.raw_tokens;
      orchRawNet += r.orchestration.raw_net;
      orchTasks += r.orchestration.t3_tasks;
      orchResidualCost += r.orchestration.residual_cost;
      orchResidualTok += r.orchestration.residual_tokens;

      dedupeCost += r.orchestration.dedupe_cost;
      dedupeTok += r.orchestration.dedupe_tokens;
      dedupeLoc += r.orchestration.dedupe_loc;
      conflictTok += r.orchestration.conflict_tokens;

      const ext = r.totals as ExtendedTotals;
      if (
        typeof ext.cache_read_tokens === "number" &&
        typeof ext.total_input_tokens === "number"
      ) {
        sumCacheRead += ext.cache_read_tokens;
        sumTotalInput += ext.total_input_tokens;
        exactChrCount += 1;
      }
    }

    const tcer = totalTok > 0 ? totalNet / (totalTok / 1_000_000) : null;
    const cpe = totalNet > 0 ? (totalCost / totalNet) * 1000 : null;
    let chrPct: number | null = null;
    if (filtered.length > 0 && exactChrCount === filtered.length) {
      chrPct = sumTotalInput > 0 ? (sumCacheRead / sumTotalInput) * 100 : null;
    } else if (filtered.length === 1 && filtered[0].totals.chr !== null) {
      chrPct = filtered[0].totals.chr * 100;
    }

    return {
      totalCost,
      totalTok,
      totalNet,
      totalTasks,
      totalExecs,
      nativeCost,
      nativeTok,
      nativeNet,
      nativeSessions,
      orchRawCost,
      orchRawTok,
      orchRawNet,
      orchTasks,
      orchResidualCost,
      orchResidualTok,
      dedupeCost,
      dedupeTok,
      dedupeLoc,
      conflictTok,
      tcer,
      cpe,
      chrPct,
    };
  }, [filtered]);

  // Pareto distribution rows
  const paretoData = useMemo(() => {
    const valOf = (r: RealProjectSummaryRow): number => {
      if (paretoMetric === "cost") return Math.max(0, r.totals.cost);
      if (paretoMetric === "net") return Math.max(0, r.totals.net);
      return Math.max(0, r.totals.tokens);
    };
    const refValOf = (rf: RealProjectRefRow): number => {
      if (paretoMetric === "cost") return Math.max(0, rf.cost);
      if (paretoMetric === "net") return Math.max(0, rf.net);
      return Math.max(0, rf.tokens);
    };

    const ranked = [...filtered]
      .map((row) => ({ row, val: valOf(row) }))
      .sort((a, b) => b.val - a.val || a.row.display.localeCompare(b.row.display));

    const grandTotal = ranked.reduce((acc, x) => acc + x.val, 0);
    const maxVal = ranked[0]?.val || 1;
    let cumulative = 0;

    const topItems = ranked.slice(0, 8).map(({ row, val }) => {
      cumulative += val;
      const sharePct = grandTotal > 0 ? (val / grandTotal) * 100 : 0;
      const cumPct = grandTotal > 0 ? (cumulative / grandTotal) * 100 : 0;
      const barWidthPct = maxVal > 0 ? (val / maxVal) * 100 : 0;
      const claudeCnt = row.refs.filter((x) => x.source === "claude").length;

      const rawSegments = row.refs
        .map((rf) => {
          const info = resolveRefDisplay(rf, claudeCnt);
          return {
            rf,
            info,
            v: refValOf(rf),
          };
        })
        .filter((s) => s.v > 0);
      const segSum = rawSegments.reduce((a, s) => a + s.v, 0);
      const segments = rawSegments.map((s) => ({
        ...s,
        pctWithinBar: segSum > 0 ? (s.v / segSum) * 100 : 0,
      }));

      return {
        row,
        val,
        sharePct,
        cumPct,
        barWidthPct,
        segments,
        claudeCnt,
      };
    });

    const restCount = Math.max(0, ranked.length - 8);
    const restVal = ranked.slice(8).reduce((acc, x) => acc + x.val, 0);
    const restPct = grandTotal > 0 ? (restVal / grandTotal) * 100 : 0;

    return { topItems, grandTotal, restCount, restVal, restPct };
  }, [filtered, paretoMetric]);

  const handleExportHtml = async () => {
    try {
      const overviewRows = sortedRows.map((r) => ({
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

  const hasDateFilter = Boolean(since || until);
  const sortArrow = (field: SortField) => {
    if (sortBy !== field) return null;
    return sortDir === "desc" ? (
      <ArrowDown
        size={11}
        style={{ verticalAlign: "-1.5px", marginLeft: 3 }}
      />
    ) : (
      <ArrowUp
        size={11}
        style={{ verticalAlign: "-1.5px", marginLeft: 3 }}
      />
    );
  };

  const grossBeforeDedupeCost = portfolio.nativeCost + portfolio.orchRawCost;
  const nativeBarPct =
    grossBeforeDedupeCost > 0
      ? (portfolio.nativeCost / grossBeforeDedupeCost) * 100
      : portfolio.totalTok > 0
        ? (portfolio.nativeTok /
            Math.max(1, portfolio.nativeTok + portfolio.orchRawTok)) *
          100
        : 100;
  const orchResidualBarPct =
    grossBeforeDedupeCost > 0
      ? (portfolio.orchResidualCost / grossBeforeDedupeCost) * 100
      : portfolio.nativeTok + portfolio.orchRawTok > 0
        ? (portfolio.orchResidualTok /
            (portfolio.nativeTok + portfolio.orchRawTok)) *
          100
        : 0;
  const dedupeBarPct = Math.max(
    0,
    100 - nativeBarPct - orchResidualBarPct,
  );

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      {/* Header Toolbar + Visible Date Filter Pill */}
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
          title="按真实工作区目录合并各工具会话数据，自动扣除编排流与原生执行器的跨源重叠，全部比率严格按 Σ分子 ÷ Σ分母 重算"
        >
          <h2 style={{ margin: 0, fontSize: 15 }}>项目聚合总览</h2>
          <span className="wb-pane-count tcer-num">{filtered.length}</span>

          <span
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 6,
              padding: "3px 10px",
              borderRadius: 999,
              fontSize: 11.5,
              background: hasDateFilter
                ? "rgba(245, 158, 11, 0.14)"
                : "rgba(255, 255, 255, 0.045)",
              border: hasDateFilter
                ? "1px solid rgba(245, 158, 11, 0.38)"
                : "1px solid var(--border-subtle)",
              color: hasDateFilter ? "#fde68a" : "var(--fg-secondary)",
            }}
            title={
              hasDateFilter
                ? "当前项目聚合结果已按所选日期区间过滤"
                : "当前统计本机全量历史会话"
            }
          >
            <Calendar size={12} />
            <span className="tcer-num">
              {hasDateFilter
                ? `筛选区间：${since || "最早"} ~ ${until || "至今"}`
                : "全量历史区间"}
            </span>
            {hasDateFilter && onClearDateFilter && (
              <button
                type="button"
                onClick={onClearDateFilter}
                style={{
                  background: "none",
                  border: "none",
                  color: "#fde68a",
                  cursor: "pointer",
                  padding: 0,
                  display: "inline-flex",
                  alignItems: "center",
                }}
                title="清除日期筛选"
              >
                <X size={12} />
              </button>
            )}
          </span>
        </div>

        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            flexWrap: "wrap",
          }}
        >
          <input
            type="search"
            className="input"
            placeholder="搜索工作区或工具…"
            style={{ width: 190, padding: "4.5px 9px" }}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
          <button
            type="button"
            className="btn btn-sm"
            disabled={loading}
            onClick={() => runScan()}
            style={{ display: "inline-flex", alignItems: "center", gap: 5 }}
          >
            <RefreshCw size={12} />
            <span>{loading ? "扫描中…" : "刷新"}</span>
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

      {/* Simpson-Safe Portfolio KPI Deck */}
      <div
        className="kpi-grid"
        style={{
          gridTemplateColumns: "repeat(auto-fit, minmax(185px, 1fr))",
        }}
      >
        <KpiCard
          label="活跃工作区"
          value={String(filtered.length)}
          tip={`跨源合并后共 ${filtered.length} 个活跃工作区（任务 ${portfolio.totalTasks}，执行会话 ${portfolio.totalExecs}）`}
          sub={`${portfolio.totalTasks} 任务 / ${portfolio.totalExecs} 会话`}
        />
        <KpiCard
          label="去重总成本"
          value={`$${portfolio.totalCost.toFixed(2)}`}
          tip="合并各工具会话并扣除编排流与原生执行器的跨源重叠成本"
          sub={
            portfolio.dedupeCost > 0 || portfolio.dedupeTok > 0
              ? `已扣重叠 -$${portfolio.dedupeCost.toFixed(2)} (${fmtTok(portfolio.dedupeTok)})`
              : `原生执行 $${portfolio.nativeCost.toFixed(2)}`
          }
        />
        <KpiCard
          label="去重总 Token"
          value={fmtTok(portfolio.totalTok)}
          tip="合并所有原生源与 T3 未重叠部分的计费 Token 总量；全盘缓存命中率按 Σ缓存命中 ÷ Σ总输入 严格重算"
          sub={
            portfolio.chrPct !== null
              ? `全盘缓存命中率 ${portfolio.chrPct.toFixed(1)}%`
              : `共 ${portfolio.nativeSessions} 原生会话`
          }
        />
        <KpiCard
          label="去重净增行"
          value={portfolio.totalNet.toLocaleString()}
          tip="跨源合并去重后的净增代码与文档行数；千行成本按 (Σ成本 ÷ Σ净增行) × 1000 严格重算"
          sub={
            portfolio.cpe !== null && portfolio.totalCost > 0
              ? `全盘千行成本 $${portfolio.cpe.toFixed(2)}`
              : undefined
          }
        />
        <KpiCard
          label="全盘聚合 TCER"
          value={portfolio.tcer !== null ? portfolio.tcer.toFixed(1) : "-"}
          compound
          tip="Simpson 无偏聚合效率基准：Σ去重净增行 ÷ Σ去重百万 Token（含基准参考语义，按规范以琥珀黄展示）"
          sub="Σ净增行 ÷ Σ百万 Token"
        />
      </div>

      {/* Two-Plane Native vs Orchestration Dedupe Conservation Bar */}
      {filtered.length > 0 && (
        <div
          className="card"
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 10,
            padding: "12px 16px",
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
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <Layers size={14} style={{ color: "var(--accent-orch-bright)" }} />
              <span style={{ fontWeight: 650, fontSize: 13 }}>
                双平面跨源对账守恒账本
              </span>
              {portfolio.conflictTok > 0 && (
                <Badge
                  tone="warn"
                  title="数值分歧项严格遵守 AGENTS.md #46 不盲目扣减原则"
                >
                  分歧保护未盲扣 {fmtTok(portfolio.conflictTok)}
                </Badge>
              )}
            </div>

            <div
              className="tcer-num"
              style={{
                fontSize: 12,
                display: "flex",
                alignItems: "center",
                gap: 8,
                flexWrap: "wrap",
                color: "var(--fg-secondary)",
              }}
            >
              <span>
                原生总计{" "}
                <strong style={{ color: "#93c5fd" }}>
                  ${portfolio.nativeCost.toFixed(2)}
                </strong>{" "}
                ({fmtTok(portfolio.nativeTok)})
              </span>
              <span>+</span>
              <span>
                编排覆盖{" "}
                <strong style={{ color: "#67e8f9" }}>
                  ${portfolio.orchRawCost.toFixed(2)}
                </strong>{" "}
                ({fmtTok(portfolio.orchRawTok)})
              </span>
              <span>−</span>
              <span>
                重叠扣减{" "}
                <strong style={{ color: "#fde68a" }}>
                  ${portfolio.dedupeCost.toFixed(2)}
                </strong>{" "}
                ({fmtTok(portfolio.dedupeTok)})
              </span>
              <span>=</span>
              <span>
                去重净值{" "}
                <strong style={{ color: "var(--metric-cost)" }}>
                  ${portfolio.totalCost.toFixed(2)}
                </strong>{" "}
                ({fmtTok(portfolio.totalTok)})
              </span>
            </div>
          </div>

          <div
            style={{
              height: 10,
              borderRadius: 999,
              overflow: "hidden",
              background: "var(--bg-0)",
              border: "1px solid var(--border-subtle)",
              display: "flex",
            }}
          >
            {nativeBarPct > 0 && (
              <div
                style={{
                  width: `${nativeBarPct}%`,
                  background: "#3b82f6",
                  transition: "width 0.25s ease",
                }}
                title={`原生执行平面：$${portfolio.nativeCost.toFixed(2)} / ${fmtTok(portfolio.nativeTok)}（${portfolio.nativeSessions} 会话）`}
              />
            )}
            {orchResidualBarPct > 0 && (
              <div
                style={{
                  width: `${orchResidualBarPct}%`,
                  background: "#06b6d4",
                  transition: "width 0.25s ease",
                }}
                title={`编排流独立增量（未重叠）：$${portfolio.orchResidualCost.toFixed(2)} / ${fmtTok(portfolio.orchResidualTok)}（T3 任务 ${portfolio.orchTasks}）`}
              />
            )}
            {dedupeBarPct > 0.05 && portfolio.dedupeTok > 0 && (
              <div
                style={{
                  width: `${dedupeBarPct}%`,
                  background:
                    "repeating-linear-gradient(135deg, rgba(245, 158, 11, 0.42), rgba(245, 158, 11, 0.42) 4px, rgba(6, 182, 212, 0.2) 4px, rgba(6, 182, 212, 0.2) 8px)",
                  transition: "width 0.25s ease",
                }}
                title={`已扣除跨源重叠：-$${portfolio.dedupeCost.toFixed(2)} / -${fmtTok(portfolio.dedupeTok)} / -${portfolio.dedupeLoc} 行`}
              />
            )}
          </div>

          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 12,
              flexWrap: "wrap",
              fontSize: 11.5,
              color: "var(--fg-muted)",
            }}
          >
            <div style={{ display: "flex", gap: 16, flexWrap: "wrap" }}>
              <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                <span
                  style={{
                    width: 8,
                    height: 8,
                    borderRadius: 2,
                    background: "#3b82f6",
                    display: "inline-block",
                  }}
                />
                原生执行平面（{portfolio.nativeSessions} 会话，净增{" "}
                {portfolio.nativeNet.toLocaleString()} 行）
              </span>
              <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                <span
                  style={{
                    width: 8,
                    height: 8,
                    borderRadius: 2,
                    background: "#06b6d4",
                    display: "inline-block",
                  }}
                />
                编排流独立未重叠部分（T3 任务 {portfolio.orchTasks}）
              </span>
              {portfolio.dedupeTok > 0 && (
                <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                  <span
                    style={{
                      width: 8,
                      height: 8,
                      borderRadius: 2,
                      background: "rgba(245, 158, 11, 0.65)",
                      display: "inline-block",
                    }}
                  />
                  跨源强关联重叠已扣减（避免双计）
                </span>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Linear Insights Multi-Project Pareto Spend & Output Visual Card */}
      {filtered.length > 0 && paretoData.grandTotal > 0 && (
        <div
          className="card"
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 12,
            padding: "14px 16px",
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
            <div>
              <div style={{ fontWeight: 650, fontSize: 13.5 }}>
                多项目帕累托分布与工具构成
              </div>
              <div style={{ fontSize: 11.5, color: "var(--fg-muted)", marginTop: 2 }}>
                按工作区横向堆叠各编程工具贡献占比，点击任意项目行可展开双平面对账明细
              </div>
            </div>

            <SegmentedTabs<ParetoMetric>
              active={paretoMetric}
              onChange={setParetoMetric}
              tabs={[
                { id: "cost", label: "按成本支出" },
                { id: "net", label: "按净增代码" },
                { id: "tokens", label: "按 Token 规模" },
              ]}
            />
          </div>

          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            {paretoData.topItems.map(
              ({ row, val, sharePct, cumPct, barWidthPct, segments, claudeCnt }) => {
                const ws = formatWorkspaceLabel(row.display, row.key);
                const isExp = expandedKey === row.key;
                const formattedVal =
                  paretoMetric === "cost"
                    ? `$${val.toFixed(2)}`
                    : paretoMetric === "tokens"
                      ? fmtTok(val)
                      : `${val.toLocaleString()} 行`;

                return (
                  <div
                    key={`pareto-${row.key}`}
                    onClick={() => setExpandedKey(isExp ? null : row.key)}
                    style={{
                      display: "grid",
                      gridTemplateColumns: "minmax(150px, 210px) 1fr minmax(150px, 195px)",
                      alignItems: "center",
                      gap: 12,
                      padding: "6px 10px",
                      borderRadius: 7,
                      cursor: "pointer",
                      background: isExp
                        ? "var(--bg-active)"
                        : "rgba(255, 255, 255, 0.02)",
                    }}
                    title={`${row.key} — 占比 ${sharePct.toFixed(1)}%，累计 ${cumPct.toFixed(1)}%`}
                  >
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 8,
                        minWidth: 0,
                      }}
                    >
                      <span
                        style={{
                          fontWeight: 600,
                          fontSize: 12.5,
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {ws.title}
                      </span>
                      <span
                        className="tcer-num"
                        style={{
                          fontSize: 11,
                          color: "var(--fg-muted)",
                          flexShrink: 0,
                        }}
                      >
                        {sharePct.toFixed(1)}%
                      </span>
                    </div>

                    <div
                      style={{
                        height: 12,
                        borderRadius: 6,
                        background: "var(--bg-0)",
                        overflow: "hidden",
                        position: "relative",
                      }}
                    >
                      <div
                        style={{
                          width: `${Math.max(2, barWidthPct)}%`,
                          height: "100%",
                          display: "flex",
                          borderRadius: 6,
                          overflow: "hidden",
                        }}
                      >
                        {segments.map((seg, si) => {
                          const segFormatted =
                            paretoMetric === "cost"
                              ? `$${seg.v.toFixed(2)}`
                              : paretoMetric === "tokens"
                                ? fmtTok(seg.v)
                                : `${seg.v.toLocaleString()} 行`;
                          return (
                            <div
                              key={`${seg.rf.source}-${si}`}
                              style={{
                                width: `${seg.pctWithinBar}%`,
                                background: seg.info.color,
                                borderRight:
                                  si < segments.length - 1
                                    ? "1px solid rgba(10, 12, 16, 0.7)"
                                    : undefined,
                              }}
                              title={`${seg.info.badgeLabel}：${segFormatted}（占该项目 ${seg.pctWithinBar.toFixed(1)}%）`}
                            />
                          );
                        })}
                      </div>
                    </div>

                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 8,
                      }}
                    >
                      <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
                        {row.refs.slice(0, 5).map((rf, ri) => {
                          const info = resolveRefDisplay(rf, claudeCnt);
                          return (
                            <SourceIcon
                              key={`${rf.source}-${ri}`}
                              source={rf.source}
                              iconKey={info.iconKey}
                              size={13}
                              title={info.badgeLabel}
                            />
                          );
                        })}
                      </div>
                      <div
                        className="tcer-num"
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 6,
                          fontSize: 12,
                        }}
                      >
                        <strong
                          style={{
                            color:
                              paretoMetric === "cost"
                                ? "var(--metric-cost)"
                                : "var(--fg-primary)",
                          }}
                        >
                          {formattedVal}
                        </strong>
                        <span
                          style={{
                            fontSize: 10.5,
                            color: "var(--fg-muted)",
                            minWidth: 42,
                            textAlign: "right",
                          }}
                          title="帕累托累计占比"
                        >
                          累 {cumPct.toFixed(0)}%
                        </span>
                      </div>
                    </div>
                  </div>
                );
              },
            )}

            {paretoData.restCount > 0 && (
              <div
                className="tcer-num"
                style={{
                  fontSize: 11.5,
                  color: "var(--fg-muted)",
                  paddingLeft: 10,
                }}
              >
                其余 {paretoData.restCount} 个长尾项目合计占比{" "}
                {paretoData.restPct.toFixed(1)}%
              </div>
            )}
          </div>
        </div>
      )}

      {/* Main All-Projects Rollup Table with Interactive Sorting */}
      {loading && rows.length === 0 ? (
        <div className="card" style={{ padding: 32, textAlign: "center" }}>
          正在扫描本地项目…
        </div>
      ) : sortedRows.length === 0 ? (
        <EmptyState
          title="未发现符合筛选条件的本地项目"
          description={
            hasDateFilter
              ? `当前日期区间（${since || "最早"} ~ ${until || "至今"}）内无活跃项目记录。`
              : undefined
          }
        />
      ) : (
        <div className="data-table-wrap">
          <div
            style={{
              padding: "9px 14px",
              borderBottom: "1px solid var(--border-subtle)",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              flexWrap: "wrap",
            }}
          >
            <span style={{ fontWeight: 600, fontSize: 12.5 }}>
              跨源工作区明细表（点击列标题或右侧快捷按钮排序）
            </span>
            <div className="pill-strip">
              {(
                [
                  ["cost", "成本"],
                  ["tokens", "Token"],
                  ["net", "净增"],
                  ["tcer", "TCER"],
                  ["sessions", "会话数"],
                ] as [SortField, string][]
              ).map(([field, label]) => {
                const active = sortBy === field;
                return (
                  <button
                    key={field}
                    type="button"
                    className={`pill-btn ${active ? "pill-btn-active" : ""}`}
                    onClick={() => toggleSort(field)}
                  >
                    <span>{label}</span>
                    {active &&
                      (sortDir === "desc" ? (
                        <ArrowDown size={11} />
                      ) : (
                        <ArrowUp size={11} />
                      ))}
                  </button>
                );
              })}
            </div>
          </div>

          <table className="data-table">
            <thead>
              <tr>
                <th>项目目录</th>
                <th>涉及工具</th>
                <th
                  className="num"
                  style={{ cursor: "pointer", userSelect: "none", whiteSpace: "nowrap" }}
                  onClick={() => toggleSort("sessions")}
                >
                  任务 / 会话{sortArrow("sessions")}
                </th>
                <th
                  className="num"
                  style={{ cursor: "pointer", userSelect: "none", whiteSpace: "nowrap" }}
                  onClick={() => toggleSort("native_cost")}
                >
                  原生源成本{sortArrow("native_cost")}
                </th>
                <th
                  className="num"
                  style={{ cursor: "pointer", userSelect: "none", whiteSpace: "nowrap" }}
                  onClick={() => toggleSort("dedupe")}
                >
                  重叠扣减{sortArrow("dedupe")}
                </th>
                <th
                  className="num"
                  style={{ cursor: "pointer", userSelect: "none", whiteSpace: "nowrap" }}
                  onClick={() => toggleSort("cost")}
                >
                  去重总成本{sortArrow("cost")}
                </th>
                <th
                  className="num"
                  style={{ cursor: "pointer", userSelect: "none", whiteSpace: "nowrap" }}
                  onClick={() => toggleSort("tokens")}
                >
                  去重总 Token{sortArrow("tokens")}
                </th>
                <th
                  className="num"
                  style={{ cursor: "pointer", userSelect: "none", whiteSpace: "nowrap" }}
                  onClick={() => toggleSort("net")}
                >
                  去重净增行{sortArrow("net")}
                </th>
                <th
                  className="num"
                  style={{
                    cursor: "pointer",
                    userSelect: "none",
                    whiteSpace: "nowrap",
                    color: "var(--metric-compound)",
                  }}
                  onClick={() => toggleSort("tcer")}
                >
                  TCER{sortArrow("tcer")}
                </th>
                <th
                  className="num"
                  style={{ cursor: "pointer", userSelect: "none", whiteSpace: "nowrap" }}
                  onClick={() => toggleSort("cpe")}
                >
                  千行成本{sortArrow("cpe")}
                </th>
              </tr>
            </thead>
            <tbody>
              {sortedRows.map((row) => {
                const isExp = expandedKey === row.key;
                const ws = formatWorkspaceLabel(row.display, row.key);
                const claudeCnt = row.refs.filter((x) => x.source === "claude").length;

                return (
                  <React.Fragment key={row.key}>
                    <tr
                      style={{
                        cursor: "pointer",
                        background: isExp ? "var(--bg-active)" : undefined,
                      }}
                      title={row.key}
                      onClick={() => setExpandedKey(isExp ? null : row.key)}
                    >
                      <td>
                        <div
                          style={{
                            fontWeight: 650,
                            display: "inline-flex",
                            alignItems: "center",
                            gap: 5,
                          }}
                        >
                          <span
                            style={{
                              display: "inline-flex",
                              color: "var(--fg-muted)",
                            }}
                          >
                            {isExp ? (
                              <ChevronDown size={13} />
                            ) : (
                              <ChevronRight size={13} />
                            )}
                          </span>
                          <span>{ws.title}</span>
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
                      <td style={{ maxWidth: 210 }}>
                        <div style={{ display: "flex", gap: 4, flexWrap: "wrap" }}>
                          {row.refs.map((rf, i) => {
                            const info = resolveRefDisplay(rf, claudeCnt);
                            return (
                              <SourceBadge
                                key={`${rf.source}-${i}`}
                                source={rf.source}
                                iconKey={info.iconKey}
                                label={info.badgeLabel}
                                iconOnly
                              />
                            );
                          })}
                        </div>
                      </td>
                      <td className="num tcer-num">
                        {row.totals.tasks} / {row.totals.executions}
                      </td>
                      <td className="num tcer-num">
                        ${row.native_totals.cost.toFixed(2)}
                      </td>
                      <td className="num tcer-num">
                        {row.orchestration.dedupe_tokens > 0 ||
                        row.orchestration.dedupe_cost > 0 ? (
                          <span style={{ color: "#67e8f9" }}>
                            -${row.orchestration.dedupe_cost.toFixed(2)} (
                            {fmtTok(row.orchestration.dedupe_tokens)})
                          </span>
                        ) : (
                          "-"
                        )}
                      </td>
                      <td
                        className="num tcer-num"
                        style={{ fontWeight: 650, color: "var(--metric-cost)" }}
                      >
                        ${row.totals.cost.toFixed(2)}
                      </td>
                      <td className="num tcer-num">{fmtTok(row.totals.tokens)}</td>
                      <td className="num tcer-num">
                        {row.totals.net.toLocaleString()}
                      </td>
                      <td
                        className={`num tcer-num ${
                          row.totals.tcer !== null ? "metric-val-compound" : ""
                        }`}
                        style={{ fontWeight: row.totals.tcer !== null ? 650 : undefined }}
                      >
                        {row.totals.tcer !== null
                          ? row.totals.tcer.toFixed(2)
                          : "-"}
                      </td>
                      <td className="num tcer-num">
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
                                <span>
                                  Token {fmtTok(row.native_totals.tokens)}
                                </span>
                                <span>
                                  成本 ${row.native_totals.cost.toFixed(2)}
                                </span>
                                <span>
                                  净增 {row.native_totals.net.toLocaleString()} 行
                                </span>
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
                                <span>
                                  原始 {fmtTok(row.orchestration.raw_tokens)}
                                </span>
                                <span>
                                  扣减 {fmtTok(row.orchestration.dedupe_tokens)}
                                </span>
                                <span>
                                  未重叠{" "}
                                  {fmtTok(row.orchestration.residual_tokens)}
                                </span>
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
                                <th
                                  className="num"
                                  style={{ color: "var(--metric-compound)" }}
                                >
                                  TCER
                                </th>
                                {onOpenProject && <th className="num">跳转</th>}
                              </tr>
                            </thead>
                            <tbody>
                              {row.refs.map((rf, idx) => {
                                const info = resolveRefDisplay(rf, claudeCnt);
                                return (
                                  <tr key={`${rf.source}-${idx}`}>
                                    <td>
                                      <div
                                        style={{
                                          display: "inline-flex",
                                          alignItems: "center",
                                          gap: 6,
                                          flexWrap: "wrap",
                                        }}
                                      >
                                        <SourceBadge
                                          source={rf.source}
                                          iconKey={info.iconKey}
                                          label={info.badgeLabel}
                                        />
                                        {info.rootHint && (
                                          <span
                                            className="tcer-mono"
                                            style={{
                                              fontSize: 11,
                                              color: "var(--fg-muted)",
                                            }}
                                          >
                                            ({info.rootHint})
                                          </span>
                                        )}
                                      </div>
                                    </td>
                                    <td>
                                      <PlaneBadge plane={rf.plane} />
                                    </td>
                                    <td className="num tcer-num">{rf.n}</td>
                                    <td className="num tcer-num">
                                      {rf.user_msgs}
                                    </td>
                                    <td className="num tcer-num">
                                      {fmtTok(rf.tokens)}
                                    </td>
                                    <td
                                      className="num tcer-num"
                                      style={{ color: "var(--metric-cost)" }}
                                    >
                                      ${rf.cost.toFixed(2)}
                                    </td>
                                    <td className="num tcer-num">
                                      {rf.net.toLocaleString()}
                                    </td>
                                    <td
                                      className={`num tcer-num ${
                                        rf.tcer !== null
                                          ? "metric-val-compound"
                                          : ""
                                      }`}
                                      style={{
                                        fontWeight:
                                          rf.tcer !== null ? 650 : undefined,
                                      }}
                                    >
                                      {rf.tcer !== null
                                        ? rf.tcer.toFixed(2)
                                        : "-"}
                                    </td>
                                    {onOpenProject && (
                                      <td className="num">
                                        <button
                                          type="button"
                                          className="btn btn-sm"
                                          style={{
                                            display: "inline-flex",
                                            alignItems: "center",
                                            gap: 3,
                                          }}
                                          onClick={(e) => {
                                            e.stopPropagation();
                                            onOpenProject(
                                              rf.source,
                                              rf.sub || row.key,
                                            );
                                          }}
                                        >
                                          <span>打开</span>
                                          <ChevronRight size={12} />
                                        </button>
                                      </td>
                                    )}
                                  </tr>
                                );
                              })}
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

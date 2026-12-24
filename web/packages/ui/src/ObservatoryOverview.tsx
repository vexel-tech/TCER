import React, { useMemo, useState } from "react";
import {
  VendorIcon,
  dominantModelId,
  shortenModelId,
} from "./BrandIcons";
import { MetricGrid, buildMetricLookup } from "./MetricGrid";
import {
  MiniSparkline,
  MultiSeriesLineChart,
  compactTelemetryNum,
  type LineSeriesPoint,
} from "./TelemetryCharts";
import { Badge } from "./primitives";
import type {
  AnalyzedProjectDto,
  Insight,
  MetricSchemaBundle,
  ReportEnvelopeDto,
} from "./types";

type ProjectChartMode = "converge" | "tcer" | "chr" | "cost";
type SessionChartMode = "context" | "loc" | "chr" | "dur";
type SessionListSort = "recent" | "cost" | "loc" | "tcer";

function shortFileName(p: string): string {
  const parts = p.split(/[/\\]/).filter(Boolean);
  if (parts.length <= 2) return parts.join("/");
  return `${parts[parts.length - 2]}/${parts[parts.length - 1]}`;
}

function fmtShortDate(ms: number | null | undefined): string {
  if (!ms || ms <= 0) return "";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "";
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  return `${mm}/${dd}`;
}

function fmtShortDateTime(ms: number | null | undefined): string {
  if (!ms || ms <= 0) return "-";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "-";
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  const hh = String(d.getHours()).padStart(2, "0");
  const mi = String(d.getMinutes()).padStart(2, "0");
  return `${mm}-${dd} ${hh}:${mi}`;
}

function insightChipTone(kind: string): "success" | "danger" | "warn" | "native" {
  if (kind === "good") return "success";
  if (kind === "drag") return "danger";
  if (kind === "cost") return "warn";
  return "native";
}

export function ObservatoryOverview({
  project,
  activeEnvelope,
  schema,
  isAggregate,
  onSelectSession,
  onOpenTranscript,
  onJumpTurn,
  onOpenModels,
  onOpenInsights,
}: {
  project: AnalyzedProjectDto;
  activeEnvelope: ReportEnvelopeDto;
  schema: MetricSchemaBundle;
  isAggregate: boolean;
  onSelectSession: (idx: number) => void;
  onOpenTranscript: (idx: number) => void;
  onJumpTurn?: (turnIndex: number) => void;
  onOpenModels?: () => void;
  onOpenInsights?: () => void;
}) {
  const [projChartMode, setProjChartMode] =
    useState<ProjectChartMode>("converge");
  const [sessChartMode, setSessChartMode] =
    useState<SessionChartMode>("context");
  const [listSort, setListSort] = useState<SessionListSort>("recent");
  const [showAllSessions, setShowAllSessions] = useState(false);

  const lookup = useMemo(() => buildMetricLookup(schema.groups), [schema.groups]);
  const dv = activeEnvelope.display_values;
  const rep = activeEnvelope.report;
  const u = rep.usage;

  // Order sessions chronologically (oldest -> newest) for 2D time-series & sparklines
  const chronoSessions = useMemo(() => {
    return project.sessions
      .map((env, origIdx) => ({
        env,
        origIdx,
        ts: env.report.usage.started_at ?? env.report.usage.ended_at ?? origIdx,
      }))
      .sort((a, b) => a.ts - b.ts || a.origIdx - b.origIdx);
  }, [project.sessions]);

  // Sparkline series (sessions in project view, turns in single-session view)
  const sparkData = useMemo(() => {
    if (isAggregate) {
      return {
        cost: chronoSessions.map((x) => x.env.report.cost),
        tokens: chronoSessions.map(
          (x) =>
            x.env.report.usage.input_tokens +
            x.env.report.usage.cache_creation_input_tokens +
            x.env.report.usage.cache_read_input_tokens +
            x.env.report.usage.output_tokens,
        ),
        tcer: chronoSessions
          .map((x) => x.env.report.tcer)
          .filter((v): v is number => v !== null && Number.isFinite(v)),
      };
    }
    const turns = u.turn_stats || [];
    return {
      cost: turns.map(
        (t) =>
          t.input_tokens +
          t.cache_write * 1.25 +
          t.cache_read * 0.1 +
          t.output_tokens * 5,
      ),
      tokens: turns.map(
        (t) => t.input_tokens + t.cache_write + t.cache_read + t.output_tokens,
      ),
      tcer: turns.map((t) => t.output_tokens),
    };
  }, [isAggregate, chronoSessions, u.turn_stats]);

  // 2D Chart Points & Series Configuration
  const chartSpec = useMemo(() => {
    if (isAggregate) {
      if (projChartMode === "converge") {
        let cumCost = 0;
        let cumLoc = 0;
        const pts: LineSeriesPoint[] = chronoSessions.map((item, idx) => {
          const r = item.env.report;
          cumCost += r.cost;
          cumLoc += r.net_loc ?? 0;
          const dateLbl = fmtShortDate(r.usage.ended_at ?? r.usage.started_at);
          const title =
            r.meta.title || r.meta.session_id?.slice(0, 10) || `会话 #${idx + 1}`;
          return {
            xLabel: dateLbl || `#${idx + 1}`,
            title,
            subtitle: fmtShortDateTime(r.usage.ended_at ?? r.usage.started_at),
            y1: Number(cumCost.toFixed(2)),
            y2: cumLoc,
            extraLines: [
              `单次 $${r.cost.toFixed(2)}  净增 ${(r.net_loc ?? 0) >= 0 ? "+" : ""}${r.net_loc ?? 0} 行`,
            ],
          };
        });
        return {
          title: "成本与产出累计曲线",
          points: pts,
          primary: {
            label: "累计成本",
            color: "#f59e0b",
            format: (v: number) => `$${v.toFixed(v >= 10 ? 1 : 2)}`,
          },
          secondary: {
            label: "累计净增行",
            color: "#3b82f6",
            unit: "行",
            format: (v: number) => compactTelemetryNum(Math.round(v)),
          },
          dualAxis: true,
          showMedian: false,
          onPick: (i: number) => {
            const target = chronoSessions[i];
            if (target) onSelectSession(target.origIdx);
          },
        };
      }

      if (projChartMode === "tcer") {
        const valid = chronoSessions.filter(
          (x) => x.env.report.tcer !== null && Number.isFinite(x.env.report.tcer),
        );
        const pts: LineSeriesPoint[] = valid.map((item, idx) => {
          const r = item.env.report;
          return {
            xLabel:
              fmtShortDate(r.usage.ended_at ?? r.usage.started_at) ||
              `#${idx + 1}`,
            title:
              r.meta.title || r.meta.session_id?.slice(0, 10) || `会话 #${idx + 1}`,
            subtitle: fmtShortDateTime(r.usage.ended_at ?? r.usage.started_at),
            y1: r.tcer ?? 0,
            extraLines: [
              `成本 $${r.cost.toFixed(2)}  净增 ${r.net_loc ?? 0} 行`,
            ],
          };
        });
        return {
          title: "会话 TCER 走势",
          points: pts,
          primary: {
            label: "TCER",
            color: "#eab308",
            unit: "行/MT",
            format: (v: number) => compactTelemetryNum(Math.round(v)),
          },
          secondary: undefined,
          dualAxis: false,
          showMedian: true,
          onPick: (i: number) => {
            const target = valid[i];
            if (target) onSelectSession(target.origIdx);
          },
        };
      }

      if (projChartMode === "chr") {
        const valid = chronoSessions.filter(
          (x) => x.env.report.chr !== null && Number.isFinite(x.env.report.chr),
        );
        const pts: LineSeriesPoint[] = valid.map((item, idx) => {
          const r = item.env.report;
          return {
            xLabel:
              fmtShortDate(r.usage.ended_at ?? r.usage.started_at) ||
              `#${idx + 1}`,
            title:
              r.meta.title || r.meta.session_id?.slice(0, 10) || `会话 #${idx + 1}`,
            subtitle: fmtShortDateTime(r.usage.ended_at ?? r.usage.started_at),
            y1: Number(((r.chr ?? 0) * 100).toFixed(1)),
          };
        });
        return {
          title: "缓存命中率走势",
          points: pts,
          primary: {
            label: "命中率",
            color: "#10b981",
            format: (v: number) => `${v.toFixed(0)}%`,
          },
          secondary: undefined,
          dualAxis: false,
          showMedian: true,
          onPick: (i: number) => {
            const target = valid[i];
            if (target) onSelectSession(target.origIdx);
          },
        };
      }

      // projChartMode === "cost"
      const pts: LineSeriesPoint[] = chronoSessions.map((item, idx) => {
        const r = item.env.report;
        return {
          xLabel:
            fmtShortDate(r.usage.ended_at ?? r.usage.started_at) ||
            `#${idx + 1}`,
          title:
            r.meta.title || r.meta.session_id?.slice(0, 10) || `会话 #${idx + 1}`,
          subtitle: fmtShortDateTime(r.usage.ended_at ?? r.usage.started_at),
          y1: Number(r.cost.toFixed(3)),
          extraLines: [`净增 ${r.net_loc ?? 0} 行  轮次 ${r.usage.assistant_msgs}`],
        };
      });
      return {
        title: "单次会话成本走势",
        points: pts,
        primary: {
          label: "单次成本",
          color: "#f59e0b",
          format: (v: number) => `$${v.toFixed(2)}`,
        },
        secondary: undefined,
        dualAxis: false,
        showMedian: true,
        onPick: (i: number) => {
          const target = chronoSessions[i];
          if (target) onSelectSession(target.origIdx);
        },
      };
    }

    // Single-Session View: Turn-level 2D Line Chart
    const turns = u.turn_stats || [];
    const compSet = new Set(u.compaction_turns || []);
    const locByTurn = new Map<number, number>();
    for (const [tIdx, add, del] of u.turn_net_locs || []) {
      locByTurn.set(tIdx, (locByTurn.get(tIdx) ?? 0) + (add - del));
    }

    if (sessChartMode === "loc") {
      let cumTok = 0;
      let cumLoc = 0;
      const pts: LineSeriesPoint[] = turns.map((t) => {
        cumTok +=
          t.input_tokens + t.cache_write + t.cache_read + t.output_tokens;
        cumLoc += locByTurn.get(t.turn) ?? 0;
        return {
          xLabel: `#${t.turn + 1}`,
          title: `回合 #${t.turn + 1}`,
          subtitle: t.model ? shortenModelId(t.model) : undefined,
          y1: cumTok,
          y2: cumLoc,
          marker: compSet.has(t.turn)
            ? "compaction"
            : t.errors > 0
              ? "error"
              : null,
        };
      });
      return {
        title: "逐轮累计用量与代码产出",
        points: pts,
        primary: {
          label: "累计 Token",
          color: "#f59e0b",
          format: compactTelemetryNum,
        },
        secondary: {
          label: "累计净增行",
          color: "#3b82f6",
          unit: "行",
          format: (v: number) => compactTelemetryNum(Math.round(v)),
        },
        dualAxis: true,
        showMedian: false,
        onPick: (i: number) => {
          const t = turns[i];
          if (t && onJumpTurn) onJumpTurn(t.turn);
        },
      };
    }

    if (sessChartMode === "chr") {
      const pts: LineSeriesPoint[] = turns.map((t) => {
        const denom = t.input_tokens + t.cache_write + t.cache_read;
        const chr = denom > 0 ? (t.cache_read / denom) * 100 : 0;
        return {
          xLabel: `#${t.turn + 1}`,
          title: `回合 #${t.turn + 1}`,
          y1: Number(chr.toFixed(1)),
          marker: compSet.has(t.turn) ? "compaction" : null,
        };
      });
      return {
        title: "逐轮缓存命中率",
        points: pts,
        primary: {
          label: "命中率",
          color: "#10b981",
          format: (v: number) => `${v.toFixed(0)}%`,
        },
        secondary: undefined,
        dualAxis: false,
        showMedian: true,
        onPick: (i: number) => {
          const t = turns[i];
          if (t && onJumpTurn) onJumpTurn(t.turn);
        },
      };
    }

    if (sessChartMode === "dur") {
      const pts: LineSeriesPoint[] = turns.map((t) => ({
        xLabel: `#${t.turn + 1}`,
        title: `回合 #${t.turn + 1}`,
        y1: t.duration_ms ? Number((t.duration_ms / 1000).toFixed(1)) : 0,
        marker: t.errors > 0 ? "error" : null,
        extraLines:
          t.tool_calls > 0 ? [`工具调用 ${t.tool_calls} 次`] : undefined,
      }));
      return {
        title: "逐轮响应耗时",
        points: pts,
        primary: {
          label: "耗时",
          color: "#38bdf8",
          unit: "s",
          format: (v: number) => `${v.toFixed(1)}s`,
        },
        secondary: undefined,
        dualAxis: false,
        showMedian: true,
        onPick: (i: number) => {
          const t = turns[i];
          if (t && onJumpTurn) onJumpTurn(t.turn);
        },
      };
    }

    // Default: sessChartMode === "context"
    const pts: LineSeriesPoint[] = turns.map((t) => {
      const totalIn = t.input_tokens + t.cache_write + t.cache_read;
      return {
        xLabel: `#${t.turn + 1}`,
        title: `回合 #${t.turn + 1}`,
        subtitle: t.model ? shortenModelId(t.model) : undefined,
        y1: totalIn,
        y2: t.output_tokens,
        marker: compSet.has(t.turn)
          ? "compaction"
          : t.errors > 0
            ? "error"
            : null,
        extraLines: [
          [
            t.tool_calls > 0 ? `工具 ${t.tool_calls}` : "",
            t.errors > 0 ? `报错 ${t.errors}` : "",
            compSet.has(t.turn) ? "触发上下文压缩" : "",
          ]
            .filter(Boolean)
            .join("  "),
        ].filter(Boolean),
      };
    });
    return {
      title: "逐轮上下文与输出演进",
      points: pts,
      primary: {
        label: "输入上下文",
        color: "#3b82f6",
        format: compactTelemetryNum,
      },
      secondary: {
        label: "输出 Token",
        color: "#22d3ee",
        format: compactTelemetryNum,
      },
      dualAxis: true,
      showMedian: false,
      onPick: (i: number) => {
        const t = turns[i];
        if (t && onJumpTurn) onJumpTurn(t.turn);
      },
    };
  }, [
    isAggregate,
    projChartMode,
    sessChartMode,
    chronoSessions,
    u.turn_stats,
    u.compaction_turns,
    u.turn_net_locs,
  ]);

  // Token Composition Stacked Segments
  const tokenSegments = useMemo(() => {
    const cr = Math.max(0, u.cache_read_input_tokens || 0);
    const cw = Math.max(0, u.cache_creation_input_tokens || 0);
    const inp = Math.max(0, u.input_tokens || 0);
    const out = Math.max(0, u.output_tokens || 0);
    const sum = cr + cw + inp + out;
    if (sum <= 0) return [];
    return [
      { key: "cr", label: "缓存读", val: cr, pct: (cr / sum) * 100, color: "#10b981" },
      { key: "cw", label: "缓存写", val: cw, pct: (cw / sum) * 100, color: "#f59e0b" },
      { key: "in", label: "输入", val: inp, pct: (inp / sum) * 100, color: "#3b82f6" },
      { key: "out", label: "输出", val: out, pct: (out / sum) * 100, color: "#38bdf8" },
    ];
  }, [u]);

  // Model Ranked List (Project uses analysis.models; Single-Session computes per_model token share)
  const modelList = useMemo(() => {
    if (isAggregate && project.models.length > 0) {
      return project.models.slice(0, 6).map((m) => ({
        id: m.comparison.model_id,
        name: m.comparison.display_name || shortenModelId(m.comparison.model_id),
        sharePct: m.comparison.cost_share > 0 ? m.comparison.cost_share : m.comparison.token_share,
        rightPrimary: `$${m.comparison.cost.toFixed(2)}`,
        rightSub: `${(m.comparison.cost_share > 0 ? m.comparison.cost_share : m.comparison.token_share).toFixed(0)}%`,
        tip: `${m.comparison.model_id}\n成本 $${m.comparison.cost.toFixed(2)} (${m.comparison.cost_share.toFixed(1)}%) | Token 份额 ${m.comparison.token_share.toFixed(1)}% | ${m.comparison.session_count} 会话`,
      }));
    }
    const entries = Object.entries(u.per_model || {});
    let totalTok = 0;
    const rows = entries.map(([id, mu]) => {
      const tok =
        (mu.input_tokens || 0) +
        (mu.cache_creation_input_tokens || 0) +
        (mu.cache_read_input_tokens || 0) +
        (mu.output_tokens || 0);
      totalTok += tok;
      return { id, tok, mu };
    });
    rows.sort((a, b) => b.tok - a.tok);
    return rows.slice(0, 6).map((r) => {
      const pct = totalTok > 0 ? (r.tok / totalTok) * 100 : 0;
      return {
        id: r.id,
        name: shortenModelId(r.id),
        sharePct: pct,
        rightPrimary: compactTelemetryNum(r.tok),
        rightSub: `${pct.toFixed(0)}%`,
        tip: `${r.id}\n输入 ${compactTelemetryNum(r.mu.input_tokens)} | 缓存读 ${compactTelemetryNum(r.mu.cache_read_input_tokens)} | 输出 ${compactTelemetryNum(r.mu.output_tokens)}`,
      };
    });
  }, [isAggregate, project.models, u.per_model]);

  // Tool Calls Ranked List
  const toolRows = useMemo(() => {
    const calls = u.tool_calls || {};
    const errs = u.tool_errors_by_tool || {};
    const arr = Object.entries(calls)
      .map(([name, cnt]) => ({
        name,
        count: Number(cnt || 0),
        errors: Number(errs[name] || 0),
      }))
      .filter((x) => x.count > 0)
      .sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));
    const total = arr.reduce((acc, x) => acc + x.count, 0);
    const maxCnt = arr[0]?.count || 1;
    return arr.slice(0, 7).map((r) => ({
      ...r,
      pct: total > 0 ? (r.count / total) * 100 : 0,
      barPct: (r.count / maxCnt) * 100,
    }));
  }, [u.tool_calls, u.tool_errors_by_tool]);

  // Project Session Leaderboard List
  const sortedSessions = useMemo(() => {
    const items = project.sessions.map((env, origIdx) => ({ env, origIdx }));
    const maxCost = Math.max(
      1e-6,
      ...items.map((x) => Math.max(0, x.env.report.cost)),
    );
    const maxLoc = Math.max(
      1,
      ...items.map((x) => Math.max(0, x.env.report.net_loc ?? 0)),
    );
    const maxTcer = Math.max(
      1,
      ...items.map((x) => Math.max(0, x.env.report.tcer ?? 0)),
    );

    items.sort((a, b) => {
      if (listSort === "cost") return b.env.report.cost - a.env.report.cost;
      if (listSort === "loc")
        return (b.env.report.net_loc ?? -1e9) - (a.env.report.net_loc ?? -1e9);
      if (listSort === "tcer")
        return (b.env.report.tcer ?? -1e9) - (a.env.report.tcer ?? -1e9);
      const ta =
        a.env.report.usage.ended_at ?? a.env.report.usage.started_at ?? 0;
      const tb =
        b.env.report.usage.ended_at ?? b.env.report.usage.started_at ?? 0;
      return tb - ta || a.origIdx - b.origIdx;
    });

    return items.map((x) => {
      const r = x.env.report;
      const barPct =
        listSort === "loc"
          ? (Math.max(0, r.net_loc ?? 0) / maxLoc) * 100
          : listSort === "tcer"
            ? (Math.max(0, r.tcer ?? 0) / maxTcer) * 100
            : (Math.max(0, r.cost) / maxCost) * 100;
      return { ...x, barPct };
    });
  }, [project.sessions, listSort]);

  // Single-Session Touched Files List (or High-Token Turns fallback)
  const sessionFileRows = useMemo(() => {
    const ftd = rep.files_touched_details || {};
    const churn = rep.high_churn_details || {};
    const entries = Object.entries(ftd)
      .map(([path, ops]) => ({
        path,
        ops: Number(ops || 0),
        churnCount: Number(churn[path] || 0),
      }))
      .sort((a, b) => b.ops - a.ops || a.path.localeCompare(b.path));
    const maxOps = entries[0]?.ops || 1;
    return entries.slice(0, 8).map((e) => ({
      ...e,
      barPct: (e.ops / maxOps) * 100,
    }));
  }, [rep.files_touched_details, rep.high_churn_details]);

  const activeInsights: Insight[] = isAggregate
    ? project.project_insights
    : activeEnvelope.insights;

  const addedLines = Math.max(0, rep.code_added ?? 0);
  const deletedLines = Math.max(0, rep.code_deleted ?? 0);
  const locSum = addedLines + deletedLines;
  const addBarPct = locSum > 0 ? (addedLines / locSum) * 100 : 100;

  return (
    <div className="obs-overview-stack">
      {/* Layer 1: Hero KPI Strip with Mini Sparklines & Zero Prose Clutter */}
      <div className="obs-kpi-strip">
        <div
          className="obs-kpi-tile"
          title={lookup.cost?.tip || "按逐消息模型计价累加的真实 API 等值成本"}
        >
          <div className="obs-kpi-head">
            <span>计费成本</span>
            {dv.cost_per_mt && dv.cost_per_mt !== "-" && dv.cost_per_mt !== "不适用" && (
              <span className="obs-kpi-pill tcer-num" title="百万 Token 综合单价">
                {dv.cost_per_mt}/MT
              </span>
            )}
          </div>
          <div className="obs-kpi-main">
            <span className="obs-kpi-val metric-val-cost tcer-num">
              {dv.cost ?? "-"}
            </span>
            <MiniSparkline values={sparkData.cost} color="#f59e0b" />
          </div>
        </div>

        <div
          className="obs-kpi-tile"
          title={lookup.total_tokens?.tip || "输入、缓存写、缓存读与输出 Token 总和"}
        >
          <div className="obs-kpi-head">
            <span>总 Token</span>
            {dv.chr && dv.chr !== "-" && dv.chr !== "不适用" && (
              <span
                className="obs-kpi-pill obs-kpi-pill-emerald tcer-num"
                title={lookup.chr?.tip || "缓存命中率"}
              >
                缓存 {dv.chr}
              </span>
            )}
          </div>
          <div className="obs-kpi-main">
            <span className="obs-kpi-val metric-val-basic tcer-num">
              {rep.usage
                ? compactTelemetryNum(
                    (u.input_tokens || 0) +
                      (u.cache_creation_input_tokens || 0) +
                      (u.cache_read_input_tokens || 0) +
                      (u.output_tokens || 0),
                  )
                : (dv.total_tokens ?? "-")}
            </span>
            <MiniSparkline values={sparkData.tokens} color="#3b82f6" />
          </div>
        </div>

        <div
          className="obs-kpi-tile"
          title={lookup.net_loc?.tip || "会话内编辑工具回放所得净增代码/文档行数"}
        >
          <div className="obs-kpi-head">
            <span>代码净增</span>
            {locSum > 0 && (
              <span className="tcer-num" style={{ fontSize: 11 }}>
                <span style={{ color: "#4ade80" }}>+{compactTelemetryNum(addedLines)}</span>
                {" / "}
                <span style={{ color: "#f87171" }}>-{compactTelemetryNum(deletedLines)}</span>
              </span>
            )}
          </div>
          <div className="obs-kpi-main">
            <span className="obs-kpi-val metric-val-basic tcer-num">
              {dv.net_loc ?? "-"}
            </span>
            {locSum > 0 && (
              <div
                className="loc-mini-bar"
                title={`新增 ${addedLines} 行 / 删除 ${deletedLines} 行`}
              >
                <div
                  style={{
                    width: `${addBarPct}%`,
                    background: "#22c55e",
                    height: "100%",
                  }}
                />
                <div
                  style={{
                    width: `${100 - addBarPct}%`,
                    background: "#ef4444",
                    height: "100%",
                  }}
                />
              </div>
            )}
          </div>
        </div>

        <div
          className="obs-kpi-tile"
          title={lookup.tcer?.tip || "每百万计费 Token 产出的净增代码行数（含参考基准）"}
        >
          <div className="obs-kpi-head">
            <span>TCER</span>
            <span
              className="obs-kpi-pill obs-kpi-pill-amber"
              title="每百万 Token 净增代码行数（琥珀色表示复合效率参考指标）"
            >
              行/MT
            </span>
          </div>
          <div className="obs-kpi-main">
            <span className="obs-kpi-val metric-val-compound tcer-num">
              {dv.tcer === "不适用" ? (
                <span className="metric-val-na">不适用</span>
              ) : (
                (dv.tcer ?? "-")
              )}
            </span>
            <MiniSparkline values={sparkData.tcer} color="#eab308" />
          </div>
        </div>

        <div
          className="obs-kpi-tile"
          title={
            isAggregate
              ? `共 ${project.n_sessions} 个主会话，累计总耗时 ${dv.duration ?? "-"}`
              : `助手响应轮次与会话时长（有效活跃时长 ${dv.active_duration ?? "-"}）`
          }
        >
          <div className="obs-kpi-head">
            <span>{isAggregate ? "会话规模" : "响应轮次"}</span>
            {dv.duration && dv.duration !== "-" && dv.duration !== "不适用" && (
              <span className="obs-kpi-pill tcer-num" title="累计会话时长">
                {dv.duration}
                {lookup.duration?.unit ? ` ${lookup.duration.unit}` : ""}
              </span>
            )}
          </div>
          <div className="obs-kpi-main">
            <span className="obs-kpi-val metric-val-basic tcer-num">
              {isAggregate ? `${project.n_sessions} 会话` : (dv.turns ?? String(u.assistant_msgs))}
            </span>
          </div>
        </div>
      </div>

      {/* Layer 2: 2D Line Chart + Token/Model Visual Bento */}
      <div className="obs-bento-row obs-bento-primary">
        <MultiSeriesLineChart
          title={chartSpec.title}
          points={chartSpec.points}
          primary={chartSpec.primary}
          secondary={chartSpec.secondary}
          dualAxis={chartSpec.dualAxis}
          showMedian={chartSpec.showMedian}
          height={216}
          onSelectIndex={chartSpec.onPick}
          headerRight={
            isAggregate ? (
              <div className="pill-strip">
                {(
                  [
                    ["converge", "收敛"],
                    ["tcer", "TCER"],
                    ["chr", "缓存率"],
                    ["cost", "成本"],
                  ] as [ProjectChartMode, string][]
                ).map(([id, lbl]) => (
                  <button
                    key={id}
                    type="button"
                    className={`pill-btn ${projChartMode === id ? "active" : ""}`}
                    onClick={() => setProjChartMode(id)}
                  >
                    {lbl}
                  </button>
                ))}
              </div>
            ) : (
              <div className="pill-strip">
                {(
                  [
                    ["context", "上下文"],
                    ["loc", "产出"],
                    ["chr", "缓存率"],
                    ["dur", "耗时"],
                  ] as [SessionChartMode, string][]
                ).map(([id, lbl]) => (
                  <button
                    key={id}
                    type="button"
                    className={`pill-btn ${sessChartMode === id ? "active" : ""}`}
                    onClick={() => setSessChartMode(id)}
                  >
                    {lbl}
                  </button>
                ))}
              </div>
            )
          }
        />

        {/* Right Bento Card: Token Composition Bar + Ranked Model Share List */}
        <div className="card obs-side-card">
          <div>
            <div className="card-header" style={{ marginBottom: 8 }}>
              <h3 className="card-title">Token 结构</h3>
              <span className="tcer-num" style={{ fontSize: 11.5, color: "var(--fg-muted)" }}>
                {dv.total_tokens ?? "-"}
              </span>
            </div>

            {tokenSegments.length > 0 ? (
              <>
                <div className="token-comp-bar">
                  {tokenSegments.map((seg) =>
                    seg.pct > 0 ? (
                      <div
                        key={seg.key}
                        style={{
                          width: `${Math.max(1.2, seg.pct)}%`,
                          background: seg.color,
                        }}
                        title={`${seg.label}：${seg.val.toLocaleString()} (${seg.pct.toFixed(1)}%)`}
                      />
                    ) : null,
                  )}
                </div>
                <div className="token-comp-legend">
                  {tokenSegments.map((seg) => (
                    <span
                      key={seg.key}
                      className="token-comp-item tcer-num"
                      title={`${seg.label}：${seg.val.toLocaleString()}`}
                    >
                      <i style={{ background: seg.color }} />
                      <span>{seg.label}</span>
                      <strong>{seg.pct.toFixed(0)}%</strong>
                    </span>
                  ))}
                </div>
              </>
            ) : (
              <div style={{ fontSize: 12, color: "var(--fg-muted)" }}>无 Token 明细</div>
            )}
          </div>

          <div className="obs-divider" />

          <div style={{ flex: 1, minHeight: 0 }}>
            <div className="card-header" style={{ marginBottom: 8 }}>
              <h3 className="card-title">模型分布</h3>
              {onOpenModels && project.models.length > 0 && (
                <button
                  type="button"
                  className="btn-link"
                  title="查看完整逐模型对比矩阵"
                  onClick={onOpenModels}
                >
                  详情 →
                </button>
              )}
            </div>

            {modelList.length === 0 ? (
              <div style={{ fontSize: 12, color: "var(--fg-muted)" }}>暂无模型记录</div>
            ) : (
              <div className="ranked-list">
                {modelList.map((m) => (
                  <div key={m.id} className="ranked-row" title={m.tip}>
                    <div className="ranked-row-label">
                      <VendorIcon model={m.id} size={14} />
                      <span>{m.name}</span>
                    </div>
                    <div className="share-bar-track">
                      <div
                        className="share-bar-fill"
                        style={{
                          width: `${Math.max(2, Math.min(100, m.sharePct))}%`,
                          background: "var(--accent-native)",
                        }}
                      />
                    </div>
                    <div className="ranked-row-val tcer-num">
                      <span>{m.rightPrimary}</span>
                      <small>{m.rightSub}</small>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>
      </div>

      {/* Layer 3: Structured Lists (Sessions / Files + Tool Calls & Diagnostic Chips) */}
      <div className="obs-bento-row obs-bento-secondary">
        {isAggregate ? (
          <div className="card">
            <div className="card-header" style={{ marginBottom: 8 }}>
              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <h3 className="card-title">会话列表</h3>
                <span className="wb-pane-count tcer-num">
                  {sortedSessions.length}
                </span>
              </div>
              <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                <div className="pill-strip">
                  {(
                    [
                      ["recent", "最新"],
                      ["cost", "成本"],
                      ["loc", "净增"],
                      ["tcer", "TCER"],
                    ] as [SessionListSort, string][]
                  ).map(([id, lbl]) => (
                    <button
                      key={id}
                      type="button"
                      className={`pill-btn ${listSort === id ? "active" : ""}`}
                      onClick={() => setListSort(id)}
                    >
                      {lbl}
                    </button>
                  ))}
                </div>
                {sortedSessions.length > 7 && (
                  <button
                    type="button"
                    className="btn-link tcer-num"
                    onClick={() => setShowAllSessions((v) => !v)}
                  >
                    {showAllSessions ? "收起" : `全部 (${sortedSessions.length})`}
                  </button>
                )}
              </div>
            </div>

            <div className="session-leader-list">
              {(showAllSessions
                ? sortedSessions
                : sortedSessions.slice(0, 7)
              ).map(({ env, origIdx, barPct }) => {
                const r = env.report;
                const domModel = dominantModelId(r.usage.models, r.usage.per_model);
                const title =
                  r.meta.title ||
                  r.meta.session_id?.slice(0, 12) ||
                  `会话 #${origIdx + 1}`;
                const net = r.net_loc ?? 0;
                return (
                  <div
                    key={`${r.meta.path}-${r.meta.session_id ?? origIdx}`}
                    className="session-leader-row"
                    title={`${title}\n单击查看该会话指标，右侧按钮直接阅读对话记录`}
                    onClick={() => onSelectSession(origIdx)}
                  >
                    <div className="session-leader-main">
                      <VendorIcon model={domModel} size={14} />
                      <span className="session-leader-title">{title}</span>
                    </div>

                    <div className="share-bar-track" style={{ width: 64, flexShrink: 0 }}>
                      <div
                        className="share-bar-fill"
                        style={{
                          width: `${Math.max(3, Math.min(100, barPct))}%`,
                          background:
                            listSort === "loc"
                              ? "#22c55e"
                              : listSort === "tcer"
                                ? "#eab308"
                                : "#3b82f6",
                        }}
                      />
                    </div>

                    <span
                      className="tcer-num session-leader-stat"
                      style={{
                        color:
                          net > 0
                            ? "#86efac"
                            : net < 0
                              ? "#fca5a5"
                              : "var(--fg-muted)",
                      }}
                      title="净增代码行"
                    >
                      {net > 0 ? `+${compactTelemetryNum(net)}` : net === 0 ? "0" : compactTelemetryNum(net)}
                    </span>

                    <span
                      className="tcer-num session-leader-stat metric-val-compound"
                      title="TCER (行/百万Token)"
                    >
                      {r.tcer !== null ? compactTelemetryNum(Math.round(r.tcer)) : "-"}
                    </span>

                    <span
                      className="tcer-num session-leader-cost metric-val-cost"
                      title="计费成本"
                    >
                      ${r.cost.toFixed(2)}
                    </span>

                    <button
                      type="button"
                      className="session-leader-jump"
                      title="打开对话记录"
                      onClick={(e) => {
                        e.stopPropagation();
                        onOpenTranscript(origIdx);
                      }}
                    >
                      ↗
                    </button>
                  </div>
                );
              })}
            </div>
          </div>
        ) : (
          <div className="card">
            <div className="card-header" style={{ marginBottom: 8 }}>
              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <h3 className="card-title">
                  {sessionFileRows.length > 0 ? "涉及文件" : "高消耗回合"}
                </h3>
                <span className="wb-pane-count tcer-num">
                  {sessionFileRows.length > 0
                    ? rep.files_touched
                    : u.turn_stats.length}
                </span>
              </div>
            </div>

            {sessionFileRows.length > 0 ? (
              <div className="ranked-list">
                {sessionFileRows.map((f) => (
                  <div
                    key={f.path}
                    className="ranked-row"
                    title={`${f.path}\n编辑操作 ${f.ops} 次${f.churnCount > 0 ? `（高频返工 ${f.churnCount} 次）` : ""}`}
                  >
                    <div className="ranked-row-label">
                      <span className="tcer-mono" style={{ fontSize: 11.5 }}>
                        {shortFileName(f.path)}
                      </span>
                      {f.churnCount > 0 && (
                        <Badge tone="warn" title={`自返工修改 ${f.churnCount} 次`}>
                          返工
                        </Badge>
                      )}
                    </div>
                    <div className="share-bar-track">
                      <div
                        className="share-bar-fill"
                        style={{
                          width: `${Math.max(4, f.barPct)}%`,
                          background:
                            f.churnCount > 0 ? "#f59e0b" : "var(--accent-orch)",
                        }}
                      />
                    </div>
                    <div className="ranked-row-val tcer-num">
                      <span>{f.ops} 次</span>
                    </div>
                  </div>
                ))}
              </div>
            ) : u.turn_stats.length > 0 ? (
              <div className="ranked-list">
                {[...u.turn_stats]
                  .sort(
                    (a, b) =>
                      b.input_tokens +
                      b.cache_write +
                      b.cache_read +
                      b.output_tokens -
                      (a.input_tokens +
                        a.cache_write +
                        a.cache_read +
                        a.output_tokens),
                  )
                  .slice(0, 7)
                  .map((t, idx, arr) => {
                    const tok =
                      t.input_tokens +
                      t.cache_write +
                      t.cache_read +
                      t.output_tokens;
                    const topTok =
                      arr[0].input_tokens +
                      arr[0].cache_write +
                      arr[0].cache_read +
                      arr[0].output_tokens;
                    return (
                      <div
                        key={`${t.turn}-${idx}`}
                        className="ranked-row"
                        style={{ cursor: onJumpTurn ? "pointer" : "default" }}
                        title={`点击跳转至回合 #${t.turn + 1}`}
                        onClick={() => onJumpTurn?.(t.turn)}
                      >
                        <div className="ranked-row-label tcer-num">
                          <span>回合 #{t.turn + 1}</span>
                          {t.errors > 0 && <Badge tone="danger">报错 {t.errors}</Badge>}
                        </div>
                        <div className="share-bar-track">
                          <div
                            className="share-bar-fill"
                            style={{
                              width: `${Math.max(4, (tok / Math.max(1, topTok)) * 100)}%`,
                              background: "var(--accent-native)",
                            }}
                          />
                        </div>
                        <div className="ranked-row-val tcer-num">
                          <span>{compactTelemetryNum(tok)}</span>
                        </div>
                      </div>
                    );
                  })}
              </div>
            ) : (
              <div style={{ fontSize: 12, color: "var(--fg-muted)" }}>
                无文件改动记录
              </div>
            )}
          </div>
        )}

        {/* Right Structured List: Tool Calls & Compact Diagnostic Chips */}
        <div className="card obs-side-card">
          <div>
            <div className="card-header" style={{ marginBottom: 8 }}>
              <h3 className="card-title">工具调用</h3>
              {u.tool_errors > 0 && (
                <Badge
                  tone="danger"
                  title={`工具报错 ${u.tool_errors} 次（错误率 ${dv.tool_error_rate ?? "-"}）`}
                >
                  报错 {u.tool_errors}
                </Badge>
              )}
            </div>

            {toolRows.length === 0 ? (
              <div style={{ fontSize: 12, color: "var(--fg-muted)" }}>
                无工具调用记录
              </div>
            ) : (
              <div className="ranked-list">
                {toolRows.map((t) => (
                  <div
                    key={t.name}
                    className="ranked-row"
                    title={`${t.name}：调用 ${t.count} 次 (${t.pct.toFixed(1)}%)${t.errors > 0 ? `，失败 ${t.errors} 次` : ""}`}
                  >
                    <div className="ranked-row-label">
                      <span className="tcer-mono" style={{ fontSize: 11.5 }}>
                        {t.name}
                      </span>
                      {t.errors > 0 && (
                        <span
                          className="tool-err-dot tcer-num"
                          title={`报错 ${t.errors} 次`}
                        >
                          {t.errors}
                        </span>
                      )}
                    </div>
                    <div className="share-bar-track">
                      <div
                        className="share-bar-fill"
                        style={{
                          width: `${Math.max(3, t.barPct)}%`,
                          background:
                            t.errors > 0 ? "#ef4444" : "rgba(148, 163, 184, 0.55)",
                        }}
                      />
                    </div>
                    <div className="ranked-row-val tcer-num">
                      <span>{t.count}</span>
                      <small>{t.pct.toFixed(0)}%</small>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>

          {isAggregate && project.file_hotspots.length > 0 && (
            <>
              <div className="obs-divider" />
              <div>
                <div className="card-header" style={{ marginBottom: 6 }}>
                  <h3 className="card-title" style={{ fontSize: 12.5 }}>
                    高频编辑文件
                  </h3>
                </div>
                <div className="hotspot-chips">
                  {project.file_hotspots.slice(0, 4).map((fh) => (
                    <span
                      key={fh.path}
                      className={`hotspot-chip ${fh.churn_sessions > 0 ? "churn" : ""}`}
                      title={`${fh.path}\n涉及 ${fh.sessions} 个会话，累计 ${fh.ops} 次操作${fh.churn_sessions > 0 ? `，${fh.churn_sessions} 个会话发生高频返工` : ""}`}
                    >
                      <span className="tcer-mono">{shortFileName(fh.path)}</span>
                      <strong className="tcer-num">{fh.ops}</strong>
                    </span>
                  ))}
                </div>
              </div>
            </>
          )}

          {activeInsights.length > 0 && (
            <>
              <div className="obs-divider" />
              <div className="insight-compact-strip">
                {activeInsights.slice(0, 3).map((ins, i) => (
                  <button
                    key={`${ins.metric}-${i}`}
                    type="button"
                    className="insight-compact-chip"
                    title={`${ins.title}\n依据：${ins.evidence}\n建议：${ins.action}`}
                    onClick={onOpenInsights}
                  >
                    <Badge tone={insightChipTone(ins.kind)}>
                      {ins.kind === "good"
                        ? "亮点"
                        : ins.kind === "drag"
                          ? "拖累"
                          : ins.kind === "cost"
                            ? "成本"
                            : "建议"}
                    </Badge>
                    <span className="insight-compact-text">{ins.title}</span>
                  </button>
                ))}
              </div>
            </>
          )}
        </div>
      </div>

      {/* Layer 4: Full SSOT Metric Matrix (Default Brief Mode, Explanations on Hover) */}
      <MetricGrid schema={schema} displayValues={dv} defaultBrief />
    </div>
  );
}

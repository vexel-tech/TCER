import React, { useMemo, useState } from "react";
import {
  Badge,
  Drawer,
  EmptyState,
  KpiCard,
  MeteringBadge,
  SourceBadge,
  type AnalyzedProjectDto,
  type ExecutionReconciliation,
  type OrchestrationUnit,
  type ReportEnvelopeDto,
} from "@tcer/ui";
import { desktopApi, type NativeSessionTargetDto } from "../ipc";

function statusLabel(status: string): {
  text: string;
  tone: "success" | "native" | "warn" | "danger" | "neutral";
} {
  switch (status) {
    case "consistent":
      return { text: "完全一致 (已对账去重)", tone: "success" };
    case "native_detailed":
      return { text: "原生更详尽 (采用原生分档)", tone: "native" };
    case "native_covering":
      return { text: "原生超集覆盖 (扣除重叠)", tone: "native" };
    case "native_authoritative":
      return { text: "原生权威计量", tone: "native" };
    case "divergent":
      return { text: "计量分歧 (保留双方绝不盲扣)", tone: "danger" };
    case "native_missing":
      return { text: "仅 T3 记录 (本地原生缺失)", tone: "warn" };
    default:
      return { text: status, tone: "neutral" };
  }
}

function unitStatusLabel(status: string): {
  text: string;
  tone: "success" | "danger" | "warn" | "neutral";
} {
  switch (status) {
    case "completed":
      return { text: "已完成", tone: "success" };
    case "failed":
    case "error":
      return { text: "失败", tone: "danger" };
    case "running":
    case "in_progress":
      return { text: "运行中", tone: "warn" };
    default:
      return { text: "已记录", tone: "neutral" };
  }
}

function locStatusText(st: string): string {
  switch (st) {
    case "consistent":
      return "一致重叠";
    case "native_covering":
      return "原生超集覆盖";
    case "divergent":
      return "行数分歧";
    case "t3_only":
      return "仅编排流记录";
    default:
      return st || "-";
  }
}

function fmtTok(n: number): string {
  if (Math.abs(n) >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (Math.abs(n) >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return String(n);
}

export function OrchestrationFlowBoard({
  project,
  activeEnvelope,
  onJumpToNative,
}: {
  project: AnalyzedProjectDto;
  activeEnvelope: ReportEnvelopeDto;
  onJumpToNative: (target: NativeSessionTargetDto) => void;
}) {
  const [selectedRecon, setSelectedRecon] =
    useState<ExecutionReconciliation | null>(null);
  const [resolvingKey, setResolvingKey] = useState<string | null>(null);
  const [resolveNote, setResolveNote] = useState<string | null>(null);

  const rep = activeEnvelope.report;
  const orch = rep.orchestration;
  const rawUnits: OrchestrationUnit[] = orch?.units ?? [];
  const recons: ExecutionReconciliation[] =
    rep.reconciliation.length > 0
      ? rep.reconciliation
      : project.sessions.flatMap((s) => s.report.reconciliation);

  // Synthesize the depth-0 Root Coordinator node when viewing a single T3 flow whose units start at depth >= 1
  const displayUnits: OrchestrationUnit[] = useMemo(() => {
    if (rawUnits.length === 0) return [];
    if (rawUnits.some((u) => u.depth === 0)) return rawUnits;
    const childCost = rawUnits.reduce((acc, u) => acc + (u.cost_usd ?? 0), 0);
    const rootCost = Math.max(0, rep.cost - childCost);
    const childIn = rawUnits.reduce(
      (acc, u) =>
        acc +
        u.input_tokens +
        u.cache_creation_input_tokens +
        u.cache_read_input_tokens,
      0,
    );
    const childOut = rawUnits.reduce((acc, u) => acc + u.output_tokens, 0);
    const rootIn = Math.max(
      0,
      rep.usage.input_tokens +
        rep.usage.cache_creation_input_tokens +
        rep.usage.cache_read_input_tokens -
        childIn,
    );
    const rootOut = Math.max(0, rep.usage.output_tokens - childOut);
    const rootNode: OrchestrationUnit = {
      unit_id: rep.meta.session_id || "root-coordinator",
      title: rep.meta.title || "根编排协调主线程",
      status: "completed",
      origin: "root",
      provider_instance_id: "t3",
      provider_key: orch?.provider_chain?.[0] || "t3",
      driver: orch?.provider_chain?.[0] || "t3",
      model: rep.usage.models[0] || "",
      depth: 0,
      started_at: rep.usage.started_at,
      completed_at: rep.usage.ended_at,
      cost_usd: rootCost,
      input_tokens: rootIn,
      cache_creation_input_tokens: 0,
      cache_read_input_tokens: 0,
      output_tokens: rootOut,
      assistant_turns: Math.max(
        1,
        rep.usage.assistant_msgs -
          rawUnits.reduce((acc, u) => acc + u.assistant_turns, 0),
      ),
      partial_usage_turns: 0,
      empty_usage_skipped: 0,
      unattributed_input_tokens: 0,
      unattributed_output_tokens: 0,
      native_ref: null,
    };
    return [rootNode, ...rawUnits];
  }, [rawUnits, rep, orch]);

  const unattributedTokens =
    rep.usage.unattributed_input_tokens + rep.usage.unattributed_output_tokens;
  const ledger = project.reconciliation_ledger;
  const locOverlap = recons.reduce(
    (acc, r) => acc + (r.loc_overlap_added - r.loc_overlap_deleted),
    0,
  );
  const userMsgOverlap = recons.reduce(
    (acc, r) => acc + (r.user_msg_overlap || 0),
    0,
  );

  const handleJump = async (r: ExecutionReconciliation) => {
    setResolvingKey(r.key);
    setResolveNote(null);
    try {
      const target = await desktopApi.resolveNativeSession(
        r.source,
        r.native_id,
        r.native_path,
      );
      if (target.found && target.project_ref) {
        setSelectedRecon(null);
        onJumpToNative(target);
      } else {
        setResolveNote(target.note);
      }
    } catch (err) {
      setResolveNote(String(err));
    } finally {
      setResolvingKey(null);
    }
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      {/* Orchestration Control-Plane Header Card */}
      <div
        className="card"
        style={{
          background:
            "linear-gradient(135deg, rgba(6, 182, 212, 0.13) 0%, rgba(19, 23, 32, 0.96) 68%)",
          borderColor: "rgba(6, 182, 212, 0.28)",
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
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <Badge tone="orch">T3 编排流</Badge>
              <MeteringBadge badge={activeEnvelope.metering_badge} />
              {orch && orch.provider_chain.length > 0 && (
                <span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                  调用链：
                  <strong style={{ color: "#67e8f9", marginLeft: 4 }}>
                    {orch.provider_chain.join(" → ")}
                  </strong>
                </span>
              )}
            </div>
            <div
              style={{
                marginTop: 6,
                fontSize: 12,
                color: "var(--fg-secondary)",
              }}
            >
              {activeEnvelope.metering_badge.detail}
            </div>
          </div>

          <div style={{ display: "flex", gap: 10, flexWrap: "wrap" }}>
            <Badge tone="neutral">
              子任务 {rawUnits.length} 个
            </Badge>
            <Badge tone="neutral">
              关联本地会话 {recons.length} 条
            </Badge>
            {unattributedTokens > 0 && (
              <Badge
                tone="warn"
                title="未标明具体模型的 Token 单独统计，不计入模型单价"
              >
                未归因 Token {fmtTok(unattributedTokens)}
              </Badge>
            )}
          </div>
        </div>
      </div>

      <div className="kpi-grid">
        <KpiCard
          label="已归因成本"
          value={activeEnvelope.display_values.cost ?? `$${rep.cost.toFixed(2)}`}
          sub={
            rep.usage.partial_usage_turns > 0
              ? `含 ${rep.usage.partial_usage_turns} 个部分记录回合`
              : "按模型单价计算"
          }
        />
        <KpiCard
          label="未归因 Token"
          value={fmtTok(unattributedTokens)}
          sub={`输入 ${fmtTok(rep.usage.unattributed_input_tokens)}，输出 ${fmtTok(
            rep.usage.unattributed_output_tokens,
          )}`}
          tip="T3 未指明具体模型的 Token 单独统计，不套用默认价格"
        />
        <KpiCard
          label="跨源重叠 Token"
          value={ledger ? fmtTok(ledger.duplicate_t3) : "0"}
          sub={
            recons.length > 0
              ? `重叠净增 ${locOverlap} 行，重叠提问 ${userMsgOverlap} 条`
              : "无跨源重叠"
          }
        />
        <KpiCard
          label="分歧保留 Token"
          value={ledger ? fmtTok(ledger.conflict) : "0"}
          sub="数值不一致时保留双方原始记录，不自动扣减"
        />
      </div>

      <div className="card">
        <div className="card-header">
          <h3 className="card-title">子任务调用树</h3>
          <span style={{ fontSize: 11.5, color: "var(--fg-muted)" }}>
            递归合并子线程，每个子任务仅统计一次
          </span>
        </div>

        {displayUnits.length === 0 ? (
          <EmptyState
            title="请在左侧选择一条工作流查看子任务调用树"
            description="项目汇总视图合并了全部工作流指标，点击左侧单条记录可查看具体调用关系。"
          />
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 7 }}>
            {displayUnits.map((u) => {
              const tot =
                u.input_tokens +
                u.cache_creation_input_tokens +
                u.cache_read_input_tokens +
                u.output_tokens;
              const unattr =
                u.unattributed_input_tokens + u.unattributed_output_tokens;
              const durSec =
                u.started_at && u.completed_at && u.completed_at >= u.started_at
                  ? ((u.completed_at - u.started_at) / 1000).toFixed(1)
                  : null;
              const uSt = unitStatusLabel(u.status);
              return (
                <div
                  key={u.unit_id}
                  style={{
                    marginLeft: Math.min(u.depth, 6) * 24,
                    padding: "10px 13px",
                    borderRadius: 8,
                    background:
                      u.depth === 0
                        ? "rgba(6, 182, 212, 0.07)"
                        : "rgba(11, 13, 18, 0.58)",
                    border: "1px solid var(--border-subtle)",
                    borderLeft: `3px solid ${
                      u.depth === 0 ? "#06b6d4" : "#3b82f6"
                    }`,
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 12,
                    flexWrap: "wrap",
                  }}
                >
                  <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
                    <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                      <Badge tone={u.depth === 0 ? "orch" : "native"}>
                        {u.depth === 0 ? "主协调线程" : `L${u.depth} 子任务`}
                      </Badge>
                      <SourceBadge source={u.driver || u.provider_key || "t3"} />
                      <strong style={{ fontSize: 13 }}>
                        {u.title || u.unit_id}
                      </strong>
                      {u.model && (
                        <span
                          className="tcer-mono"
                          style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}
                        >
                          {u.model}
                        </span>
                      )}
                      <Badge tone={uSt.tone}>{uSt.text}</Badge>
                    </div>
                    <div
                      style={{
                        fontSize: 11.5,
                        color: "var(--fg-muted)",
                        display: "flex",
                        gap: 12,
                        flexWrap: "wrap",
                      }}
                    >
                      <span>
                        ID: <span className="tcer-mono">{u.unit_id}</span>
                      </span>
                      {u.native_ref && (
                        <span>
                          关联会话:{" "}
                          <span className="tcer-mono">
                            {u.native_ref.driver}:{u.native_ref.native_id}
                          </span>{" "}
                          ({u.native_ref.strength === "strong" ? "强关联" : "弱关联"})
                        </span>
                      )}
                      {durSec && <span>耗时 {durSec}s</span>}
                    </div>
                  </div>

                  <div
                    className="tcer-num"
                    style={{ textAlign: "right", fontSize: 12 }}
                  >
                    <div
                      style={{
                        fontWeight: 600,
                        display: "inline-flex",
                        gap: 8,
                        alignItems: "baseline",
                      }}
                    >
                      <span style={{ color: "var(--metric-cost)" }}>
                        {u.cost_usd !== null ? `$${u.cost_usd.toFixed(3)}` : "-"}
                      </span>
                      <span>{fmtTok(tot)} tok</span>
                    </div>
                    <div style={{ fontSize: 11, color: "var(--fg-muted)" }}>
                      {u.assistant_turns} 回合
                      {u.partial_usage_turns > 0
                        ? `（含 ${u.partial_usage_turns} 轮部分记录）`
                        : ""}
                      {unattr > 0 ? `，未归因 ${fmtTok(unattr)}` : ""}
                    </div>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </div>

      <div className="data-table-wrap">
        <div
          style={{
            padding: "11px 14px",
            background: "var(--bg-2)",
            borderBottom: "1px solid var(--border-subtle)",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
          }}
        >
          <div style={{ fontWeight: 600 }}>
            关联本地会话核对
          </div>
          {resolveNote && (
            <span style={{ fontSize: 12, color: "#fcd34d" }}>{resolveNote}</span>
          )}
        </div>
        {recons.length === 0 ? (
          <div style={{ padding: 20, color: "var(--fg-secondary)" }}>
            当前工作流没有关联外部原生执行器强引用（或全部在编排器内部完成）。
          </div>
        ) : (
          <table className="data-table">
            <thead>
              <tr>
                <th>原生执行器</th>
                <th>原生线程标识</th>
                <th>对账裁决状态</th>
                <th className="num">T3 侧 Token</th>
                <th className="num">原生侧 Token</th>
                <th className="num">T3 侧净增行</th>
                <th className="num">原生侧净增行</th>
                <th>操作</th>
              </tr>
            </thead>
            <tbody>
              {recons.map((r) => {
                const st = statusLabel(r.status);
                return (
                  <tr key={`${r.key}-${r.native_id}`}>
                    <td>
                      <SourceBadge source={r.source} />
                    </td>
                    <td className="tcer-mono" style={{ fontSize: 11.5 }}>
                      {r.native_id}
                    </td>
                    <td>
                      <Badge tone={st.tone} title={r.note}>
                        {st.text}
                      </Badge>
                    </td>
                    <td className="num">{fmtTok(r.t3_tokens)}</td>
                    <td className="num">{fmtTok(r.native_tokens)}</td>
                    <td className="num">
                      +{r.t3_loc_added} / -{r.t3_loc_deleted}
                    </td>
                    <td className="num">
                      +{r.native_loc_added} / -{r.native_loc_deleted}
                    </td>
                    <td>
                      <div style={{ display: "flex", gap: 6 }}>
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={() => setSelectedRecon(r)}
                        >
                          对账明细
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm btn-primary"
                          disabled={resolvingKey === r.key}
                          onClick={() => handleJump(r)}
                        >
                          {resolvingKey === r.key ? "定位中…" : "跳转原生会话"}
                        </button>
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      {/* Reconciliation Detail Drawer */}
      <Drawer
        open={selectedRecon !== null}
        title="本地会话核对明细"
        onClose={() => setSelectedRecon(null)}
      >
        {selectedRecon && (
          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div className="card">
              <div style={{ display: "flex", alignItems: "center", gap: 8, marginBottom: 8 }}>
                <SourceBadge source={selectedRecon.source} />
                <Badge tone={statusLabel(selectedRecon.status).tone}>
                  {statusLabel(selectedRecon.status).text}
                </Badge>
              </div>
              <div className="tcer-mono" style={{ fontSize: 12, marginBottom: 6 }}>
                原生线程标识：{selectedRecon.native_id}
              </div>
              {selectedRecon.native_path && (
                <div
                  className="tcer-mono"
                  style={{ fontSize: 11.5, color: "var(--fg-secondary)", wordBreak: "break-all" }}
                >
                  本地文件：{selectedRecon.native_path}
                </div>
              )}
              {selectedRecon.note && (
                <div style={{ marginTop: 8, fontSize: 12.5, color: "var(--fg-secondary)" }}>
                  核对说明：{selectedRecon.note}
                </div>
              )}
            </div>

            <div className="data-table-wrap">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>计量维度</th>
                    <th className="num">T3 编排记录</th>
                    <th className="num">本地执行器记录</th>
                  </tr>
                </thead>
                <tbody>
                  <tr>
                    <td>总 Token</td>
                    <td className="num">{selectedRecon.t3_tokens.toLocaleString()}</td>
                    <td className="num">{selectedRecon.native_tokens.toLocaleString()}</td>
                  </tr>
                  <tr>
                    <td>计费成本 (USD)</td>
                    <td className="num" style={{ color: "var(--metric-cost)" }}>
                      {selectedRecon.t3_cost_usd !== null
                        ? `$${selectedRecon.t3_cost_usd.toFixed(4)}`
                        : "-"}
                    </td>
                    <td className="num" style={{ color: "var(--metric-cost)" }}>
                      {selectedRecon.native_cost_usd !== null
                        ? `$${selectedRecon.native_cost_usd.toFixed(4)}`
                        : "-"}
                    </td>
                  </tr>
                  <tr>
                    <td>代码新增 / 删除</td>
                    <td className="num">
                      +{selectedRecon.t3_loc_added} / -{selectedRecon.t3_loc_deleted}
                    </td>
                    <td className="num">
                      +{selectedRecon.native_loc_added} / -{selectedRecon.native_loc_deleted}
                    </td>
                  </tr>
                  <tr>
                    <td>代码行核对 / 重叠行数</td>
                    <td className="num">{locStatusText(selectedRecon.loc_status)}</td>
                    <td className="num">
                      +{selectedRecon.loc_overlap_added} / -
                      {selectedRecon.loc_overlap_deleted} (匹配事件{" "}
                      {selectedRecon.loc_matched_events})
                    </td>
                  </tr>
                  <tr>
                    <td>用户提问数 / 重叠数</td>
                    <td className="num">{selectedRecon.t3_user_msgs}</td>
                    <td className="num">
                      {selectedRecon.native_user_msgs} (重叠{" "}
                      {selectedRecon.user_msg_overlap})
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>

            <div>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => handleJump(selectedRecon)}
              >
                跳转到本地会话与对话记录
              </button>
            </div>
          </div>
        )}
      </Drawer>
    </div>
  );
}

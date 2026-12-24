import React, { useEffect, useMemo, useState } from "react";
import {
  Badge,
  CodeBlock,
  CopyButton,
  Drawer,
  EmptyState,
  MarkdownBlock,
  Modal,
  WaddingtonPhasePortrait,
  type AnalyzedProjectDto,
  type Insight,
  type ReportEnvelopeDto,
} from "@tcer/ui";
import {
  desktopApi,
  type ExecutedOutboundResultDto,
  type LlmPrefs,
  type PreparedOutboundRequestDto,
  type TypesafeUsageStats,
} from "../ipc";

function insightTone(kind: string): {
  label: string;
  tone: "success" | "danger" | "warn" | "native";
} {
  switch (kind) {
    case "good":
      return { label: "效率亮点", tone: "success" };
    case "drag":
      return { label: "效能拖累", tone: "danger" };
    case "cost":
      return { label: "成本预警", tone: "warn" };
    default:
      return { label: "优化建议", tone: "native" };
  }
}

function reportKindLabel(k: string): string {
  switch (k) {
    case "dynamics":
      return "收敛轨迹分析";
    case "convergence":
      return "会话收敛诊断";
    case "jev_cascade":
      return "Jev 双阶段复核";
    case "weekly":
      return "周报润色";
    case "ambiguity":
      return "术语歧义检测";
    case "lookup":
      return "反向查词";
    default:
      return k || "语义分析";
  }
}

function fmtSavedTime(raw: unknown): string {
  if (!raw) return "-";
  if (typeof raw === "string") {
    const parsed = Date.parse(raw);
    if (!Number.isNaN(parsed)) {
      return new Date(parsed).toLocaleString("zh-CN");
    }
    return raw;
  }
  const n = Number(raw);
  if (Number.isNaN(n) || n <= 0) return "-";
  const ms = n > 1e11 ? n : n * 1000;
  return new Date(ms).toLocaleString("zh-CN");
}

export function InsightsPanel({
  project,
  activeEnvelope,
  isAggregate,
}: {
  project: AnalyzedProjectDto;
  activeEnvelope: ReportEnvelopeDto;
  isAggregate: boolean;
}) {
  const insights: Insight[] = isAggregate
    ? project.project_insights
    : activeEnvelope.insights;

  const toolRows = useMemo(() => {
    const calls = activeEnvelope.report.usage.tool_calls || {};
    const errs = activeEnvelope.report.usage.tool_errors_by_tool || {};
    return Object.entries(calls)
      .map(([name, cnt]) => ({
        name,
        count: Number(cnt || 0),
        errors: Number(errs[name] || 0),
      }))
      .sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));
  }, [activeEnvelope]);

  const totalToolCalls = useMemo(
    () => toolRows.reduce((acc, r) => acc + r.count, 0),
    [toolRows],
  );

  const tp = project.tool_profile;
  const hasExtensions =
    (tp?.skills?.length ?? 0) > 0 ||
    (tp?.agents?.length ?? 0) > 0 ||
    (tp?.mcp?.length ?? 0) > 0;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      {/* Offline Rule-Based Insights */}
      <div className="card">
        <div className="card-header">
          <h3 className="card-title">
            {isAggregate ? "项目诊断建议" : "会话诊断建议"}
          </h3>
          <Badge tone="neutral">本地规则分析</Badge>
        </div>
        {insights.length === 0 ? (
          <div style={{ color: "var(--fg-secondary)", fontSize: 12.5 }}>
            当前各项核心效率与返工指标均处于良性基准区间，未触发异常拖累或成本告警。
          </div>
        ) : (
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(320px, 1fr))",
              gap: 10,
            }}
          >
            {insights.map((ins, i) => {
              const t = insightTone(ins.kind);
              return (
                <div
                  key={`${ins.metric}-${i}`}
                  style={{
                    padding: "12px 14px",
                    borderRadius: 8,
                    background: "rgba(11, 13, 18, 0.55)",
                    border: "1px solid var(--border-subtle)",
                    display: "flex",
                    flexDirection: "column",
                    gap: 6,
                  }}
                >
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                    }}
                  >
                    <Badge tone={t.tone}>{t.label}</Badge>
                    <span
                      className="tcer-mono"
                      style={{ fontSize: 11, color: "var(--fg-muted)" }}
                    >
                      {ins.metric}
                    </span>
                  </div>
                  <div style={{ fontWeight: 600, fontSize: 13.5 }}>
                    {ins.title}
                  </div>
                  <div style={{ fontSize: 12, color: "#93c5fd" }}>
                    实测依据：{ins.evidence}
                  </div>
                  <div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                    改进动作：{ins.action}
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </div>

      {/* Copyable CLAUDE.md / AGENTS.md Rule Suggestions */}
      {project.claude_md_suggestions.length > 0 && (
        <div className="card">
          <div className="card-header">
            <h3 className="card-title">
              可一键写入项目规则文件（CLAUDE.md / AGENTS.md）的工程约束建议
            </h3>
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            {project.claude_md_suggestions.map((s, idx) => (
              <div
                key={idx}
                style={{
                  padding: "11px 14px",
                  borderRadius: 8,
                  background: "var(--bg-1)",
                  border: "1px solid var(--border-subtle)",
                }}
              >
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    marginBottom: 6,
                  }}
                >
                  <span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                    触发依据：{s.evidence}
                  </span>
                  <CopyButton text={s.rule} label="复制规则条目" />
                </div>
                <pre
                  className="tcer-mono"
                  style={{
                    margin: 0,
                    whiteSpace: "pre-wrap",
                    fontSize: 12,
                    color: "#e2e8f0",
                  }}
                >
                  {s.rule}
                </pre>
              </div>
            ))}
          </div>
        </div>
      )}

      {/* Workflow & Horizon Recommendations */}
      {(project.feature_suggestions.length > 0 ||
        project.horizon_suggestions.length > 0) && (
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(340px, 1fr))",
            gap: 14,
          }}
        >
          {project.feature_suggestions.length > 0 && (
            <div className="card">
              <div className="card-header">
                <h3 className="card-title">协作习惯处方（可直接复制发给 AI）</h3>
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                {project.feature_suggestions.map((r, idx) => (
                  <div
                    key={idx}
                    style={{
                      padding: "10px 12px",
                      borderRadius: 7,
                      background: "var(--bg-1)",
                      border: "1px solid var(--border-subtle)",
                    }}
                  >
                    <div
                      style={{
                        display: "flex",
                        justifyContent: "space-between",
                        alignItems: "center",
                      }}
                    >
                      <strong>{r.title}</strong>
                      <CopyButton text={r.prompt} label="复制提示词" />
                    </div>
                    <div
                      style={{
                        fontSize: 11.5,
                        color: "var(--fg-secondary)",
                        margin: "4px 0 6px",
                      }}
                    >
                      {r.why}
                    </div>
                    <div
                      style={{
                        fontSize: 12,
                        padding: "6px 9px",
                        borderRadius: 5,
                        background: "rgba(59, 130, 246, 0.08)",
                      }}
                    >
                      {r.prompt}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}

          {project.horizon_suggestions.length > 0 && (
            <div className="card">
              <div className="card-header">
                <h3 className="card-title">高阶自治工作流跃迁</h3>
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                {project.horizon_suggestions.map((r, idx) => (
                  <div
                    key={idx}
                    style={{
                      padding: "10px 12px",
                      borderRadius: 7,
                      background: "var(--bg-1)",
                      border: "1px solid var(--border-subtle)",
                    }}
                  >
                    <div
                      style={{
                        display: "flex",
                        justifyContent: "space-between",
                        alignItems: "center",
                      }}
                    >
                      <strong>{r.title}</strong>
                      <CopyButton text={r.prompt} label="复制提示词" />
                    </div>
                    <div
                      style={{
                        fontSize: 11.5,
                        color: "var(--fg-secondary)",
                        margin: "4px 0 6px",
                      }}
                    >
                      {r.why}
                    </div>
                    <div
                      style={{
                        fontSize: 12,
                        padding: "6px 9px",
                        borderRadius: 5,
                        background: "rgba(6, 182, 212, 0.09)",
                      }}
                    >
                      {r.prompt}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}
        </div>
      )}

      {/* Skills / Subagents / MCP Extension Profile */}
      {hasExtensions && (
        <div className="card">
          <div className="card-header">
            <h3 className="card-title">技能、子代理与外部工具扩展画像</h3>
          </div>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            {tp.skills.map(([name, cnt]) => (
              <Badge key={`skill-${name}`} tone="native">
                技能 {name} × {cnt}
              </Badge>
            ))}
            {tp.agents.map(([name, cnt]) => (
              <Badge key={`agent-${name}`} tone="orch">
                子代理 {name} × {cnt}
              </Badge>
            ))}
            {tp.mcp.map(([name, cnt]) => (
              <Badge key={`mcp-${name}`} tone="neutral">
                外部扩展 {name} × {cnt}
              </Badge>
            ))}
          </div>
        </div>
      )}

      {/* Project Hotspots & Tool Profile */}
      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(340px, 1fr))",
          gap: 14,
        }}
      >
        <div className="data-table-wrap">
          <div
            style={{
              padding: "10px 14px",
              fontWeight: 600,
              borderBottom: "1px solid var(--border-subtle)",
            }}
          >
            热点编辑文件与返工频次前 15 项
          </div>
          {project.file_hotspots.length === 0 ? (
            <div style={{ padding: 16, color: "var(--fg-secondary)" }}>
              暂无热点文件编辑记录。
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>文件</th>
                  <th className="num">涉及会话</th>
                  <th className="num">编辑次数</th>
                  <th className="num">高返工会话</th>
                </tr>
              </thead>
              <tbody>
                {project.file_hotspots.slice(0, 15).map((fh) => (
                  <tr key={fh.path}>
                    <td className="tcer-mono" style={{ fontSize: 11.5 }}>
                      {fh.path}
                    </td>
                    <td className="num">{fh.sessions}</td>
                    <td className="num">{fh.ops}</td>
                    <td
                      className="num"
                      style={{
                        color: fh.churn_sessions > 0 ? "#fca5a5" : undefined,
                      }}
                    >
                      {fh.churn_sessions}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>

        <div className="data-table-wrap">
          <div
            style={{
              padding: "10px 14px",
              fontWeight: 600,
              borderBottom: "1px solid var(--border-subtle)",
            }}
          >
            工具调用画像与失败分布（共 {totalToolCalls.toLocaleString()} 次）
          </div>
          {toolRows.length === 0 ? (
            <div style={{ padding: 16, color: "var(--fg-secondary)" }}>
              暂无工具调用统计。
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>工具名称</th>
                  <th className="num">调用次数</th>
                  <th className="num">失败次数</th>
                </tr>
              </thead>
              <tbody>
                {toolRows.slice(0, 15).map((row) => (
                  <tr key={row.name}>
                    <td className="tcer-mono">{row.name}</td>
                    <td className="num">{row.count.toLocaleString()}</td>
                    <td
                      className="num"
                      style={{ color: row.errors > 0 ? "#fca5a5" : undefined }}
                    >
                      {row.errors}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      </div>
    </div>
  );
}

/**
 * Unskippable Outbound Confirmation Modal — enforces TCER's strict offline & privacy boundary.
 */
export function OutboundConfirmModal({
  open,
  task,
  sessionIndex,
  inputText,
  onClose,
  onCompleted,
}: {
  open: boolean;
  task: string;
  sessionIndex: number | null;
  inputText?: string | null;
  onClose: () => void;
  onCompleted: (result: ExecutedOutboundResultDto) => void;
}) {
  const [scopes, setScopes] = useState<string[]>(["metrics", "dialog", "tools"]);
  const [detail, setDetail] = useState<string>("full");
  const [prepared, setPrepared] = useState<PreparedOutboundRequestDto | null>(
    null,
  );
  const [loadingPrep, setLoadingPrep] = useState(false);
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open || !task) return;
    let cancelled = false;
    setLoadingPrep(true);
    setError(null);
    desktopApi
      .prepareLlmRequest({
        task,
        sessionIndex,
        scopesOverride: scopes,
        dialogDetailOverride: detail,
        inputText: inputText ?? null,
      })
      .then((res) => {
        if (!cancelled) setPrepared(res);
      })
      .catch((err) => {
        if (!cancelled) setError(String(err));
      })
      .finally(() => {
        if (!cancelled) setLoadingPrep(false);
      });
    return () => {
      cancelled = true;
    };
  }, [open, task, sessionIndex, scopes.join(","), detail, inputText]);

  const toggleScope = (k: string) => {
    setScopes((prev) =>
      prev.includes(k)
        ? prev.filter((x) => x !== k)
        : [...prev, k],
    );
  };

  const handleConfirmSend = async () => {
    setSending(true);
    setError(null);
    try {
      const res = await desktopApi.executeConfirmedLlm({
        confirmed: true,
        task,
        sessionIndex,
        scopesOverride: scopes,
        dialogDetailOverride: detail,
        inputText: inputText ?? null,
      });
      onCompleted(res);
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setSending(false);
    }
  };

  return (
    <Modal
      open={open}
      large
      title="外发网络请求审查与确认（离线隐私门禁）"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>
            取消（保持零联网）
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={
              sending ||
              loadingPrep ||
              !prepared ||
              prepared.warnings.length > 0
            }
            onClick={handleConfirmSend}
          >
            {sending
              ? "正在请求远端模型…"
              : "我已核验外发载荷，确认发送"}
          </button>
        </>
      }
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div
          className="card"
          style={{
            background: "rgba(59, 130, 246, 0.08)",
            borderColor: "rgba(59, 130, 246, 0.3)",
            fontSize: 12,
          }}
        >
          TCER 默认纯离线运行。本次操作将向您自行配置的外部模型接口发送以下明文数据，请逐项核对目标地址、出境字段范围与完整载荷后再确认。
        </div>

        {(task === "convergence" ||
          task === "dynamics" ||
          task === "jev_cascade") && (
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 12,
              flexWrap: "wrap",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
              <span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                允许出境范围：
              </span>
              {[
                ["metrics", "指标与时序摘要"],
                ["dialog", "用户与 AI 对话"],
                ["tools", "工具调用与反馈"],
              ].map(([k, lbl]) => (
                <label
                  key={k}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 5,
                    fontSize: 12.5,
                    cursor: "pointer",
                  }}
                >
                  <input
                    type="checkbox"
                    checked={scopes.includes(k)}
                    onChange={() => toggleScope(k)}
                  />
                  {lbl}
                </label>
              ))}
            </div>

            <select
              className="select"
              value={detail}
              onChange={(e) => setDetail(e.target.value)}
            >
              <option value="standard">采样密度：标准采样</option>
              <option value="rich">采样密度：详尽采样</option>
              <option value="full">采样密度：全量采样</option>
            </select>
          </div>
        )}

        {error && (
          <div
            className="card"
            style={{ borderColor: "rgba(239,68,68,0.45)", color: "#fca5a5" }}
          >
            {error}
          </div>
        )}

        {loadingPrep ? (
          <div style={{ padding: 20, textAlign: "center" }}>
            正在本地组装外发提示词并估算 Token…
          </div>
        ) : (
          prepared && (
            <>
              {prepared.warnings.map((w, idx) => (
                <div
                  key={idx}
                  className="card"
                  style={{
                    borderColor: "rgba(245, 158, 11, 0.45)",
                    color: "#fde68a",
                    fontSize: 12.5,
                  }}
                >
                  ⚠️ {w}
                </div>
              ))}

              <div className="data-table-wrap">
                <table className="data-table">
                  <tbody>
                    <tr>
                      <th style={{ width: 140 }}>推理引擎</th>
                      <td>
                        <Badge
                          tone={
                            prepared.engine === "typesafe" ? "orch" : "native"
                          }
                        >
                          {prepared.engine === "typesafe"
                            ? "TypeSafe Jev 概率引擎"
                            : "OpenAI 兼容模型接口"}
                        </Badge>
                      </td>
                      <th style={{ width: 140 }}>模型名称</th>
                      <td className="tcer-mono">{prepared.model || "-"}</td>
                    </tr>
                    <tr>
                      <th>外发目标地址</th>
                      <td className="tcer-mono" colSpan={3}>
                        {prepared.endpoint_url}
                      </td>
                    </tr>
                    <tr>
                      <th>出境范围摘要</th>
                      <td>{prepared.scope_summary}</td>
                      <th>预估输入规模</th>
                      <td className="tcer-num">
                        ≈ {prepared.estimated_tokens.toLocaleString()} Token
                      </td>
                    </tr>
                  </tbody>
                </table>
              </div>

              <CodeBlock
                title="系统指令明文"
                code={prepared.system_prompt}
                maxHeight={150}
              />
              <CodeBlock
                title="实际外发载荷明文"
                code={prepared.user_payload}
                maxHeight={260}
              />
            </>
          )
        )}
      </div>
    </Modal>
  );
}

export function SemanticsAndDynamicsPanel({
  sessionIndex,
  initialLlmPrefs,
  initialTypesafeUsage,
  initialTypesafeCost,
  onSelectTurn,
}: {
  sessionIndex: number | null;
  initialLlmPrefs: LlmPrefs;
  initialTypesafeUsage: TypesafeUsageStats;
  initialTypesafeCost: number;
  onSelectTurn?: (turn: number) => void;
}) {
  const [cfg, setCfg] = useState<LlmPrefs>(initialLlmPrefs);
  const [configOpen, setConfigOpen] = useState(false);
  const [testingConn, setTestingConn] = useState(false);
  const [connMsg, setConnMsg] = useState<string | null>(null);

  const [pendingTask, setPendingTask] = useState<string | null>(null);
  const [latestResult, setLatestResult] =
    useState<ExecutedOutboundResultDto | null>(null);
  const [savedReports, setSavedReports] = useState<Record<string, unknown>[]>(
    [],
  );
  const [activeSaved, setActiveSaved] = useState<Record<
    string,
    unknown
  > | null>(null);
  const [tsUsage, setTsUsage] =
    useState<TypesafeUsageStats>(initialTypesafeUsage);
  const [tsCost, setTsCost] = useState<number>(initialTypesafeCost);

  const refreshSaved = (autoSelectFirst = false) => {
    desktopApi
      .listSavedLlmReports()
      .then((list) => {
        setSavedReports(list);
        if (autoSelectFirst && list.length > 0) {
          setActiveSaved((prev) => prev ?? list[0]);
        }
      })
      .catch(() => {});
  };

  useEffect(() => {
    refreshSaved(true);
  }, []);

  const handleSaveCfg = async () => {
    try {
      const saved = await desktopApi.saveLlmConfig(cfg);
      setCfg(saved);
      setConnMsg("配置已保存至本地配置文件");
    } catch (err) {
      setConnMsg(`保存失败：${String(err)}`);
    }
  };

  const handleTestConn = async () => {
    setTestingConn(true);
    setConnMsg(null);
    try {
      const reply = await desktopApi.testLlmConnection(
        cfg.base_url,
        cfg.api_key,
        cfg.model,
      );
      setConnMsg(`连接成功：${reply}`);
    } catch (err) {
      setConnMsg(`连接失败：${String(err)}`);
    } finally {
      setTestingConn(false);
    }
  };

  const activeMarkdown = activeSaved
    ? String(activeSaved.markdown ?? "")
    : latestResult?.markdown ?? "";
  const activeDynamics = activeSaved
    ? (activeSaved.dynamics as Record<string, unknown> | null)
    : latestResult?.structured ?? null;

  const tsReq = Number(tsUsage?.requests ?? 0);
  const tsIn = Number(tsUsage?.input_tokens ?? 0);
  const tsOut = Number(tsUsage?.output_tokens ?? 0);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      {/* Action Header */}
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
          <h3 className="card-title">语义与收敛分析</h3>
          <div style={{ fontSize: 12, color: "var(--fg-secondary)", marginTop: 3 }}>
            支持自配大模型接口与 TypeSafe Jev 引擎；每次请求前均会展示明文数据供确认，不影响本地实测指标。
          </div>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          <button
            type="button"
            className="btn"
            onClick={() => setConfigOpen(true)}
          >
            接口设置
          </button>
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => {
              setPendingTask("convergence");
            }}
          >
            收敛诊断
          </button>
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => {
              setPendingTask("dynamics");
            }}
          >
            收敛轨迹分析
          </button>
          <button
            type="button"
            className="btn btn-orch"
            onClick={() => {
              setPendingTask("jev_cascade");
            }}
          >
            Jev 双阶段复核
          </button>
        </div>
      </div>

      {/* TypeSafe Usage Meter */}
      <div
        className="card"
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          fontSize: 12,
          color: "var(--fg-secondary)",
          flexWrap: "wrap",
          gap: 8,
        }}
      >
        <div
          className="tcer-num"
          style={{ display: "flex", gap: 14, flexWrap: "wrap" }}
        >
          <span>TypeSafe Jev 本地累计：{tsReq.toLocaleString()} 次请求</span>
          <span>
            输入 {tsIn.toLocaleString()} / 输出 {tsOut.toLocaleString()} Token
          </span>
          <span>
            估算费用{" "}
            <span style={{ color: "var(--metric-cost)" }}>
              ${Number(tsCost || 0).toFixed(4)}
            </span>
          </span>
        </div>
        <button
          type="button"
          className="btn btn-sm"
          onClick={async () => {
            await desktopApi.clearTypesafeCache();
            setConnMsg("已清空本地 TypeSafe 缓存");
          }}
        >
          清空本地 Jev 缓存
        </button>
      </div>

      {/* Waddington Phase Portrait + Report Reader */}
      {activeDynamics && (
        <WaddingtonPhasePortrait
          dynamics={activeDynamics}
          onSelectTurn={onSelectTurn}
        />
      )}

      {activeMarkdown ? (
        <div className="card">
          <div className="card-header">
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <h3 className="card-title">分析报告</h3>
              {activeSaved && (
                <Badge tone="orch">
                  {reportKindLabel(String(activeSaved.kind ?? ""))}
                </Badge>
              )}
            </div>
            <CopyButton text={activeMarkdown} label="复制报告全文" />
          </div>
          {latestResult &&
            !activeSaved &&
            latestResult.audit_warnings.length > 0 && (
              <div
                style={{
                  marginBottom: 10,
                  padding: "8px 12px",
                  borderRadius: 6,
                  background: "rgba(245, 158, 11, 0.12)",
                  color: "#fde68a",
                  fontSize: 12,
                }}
              >
                质量自检提示：{latestResult.audit_warnings.join("；")}
              </div>
            )}
          <MarkdownBlock text={activeMarkdown} />
        </div>
      ) : (
        <EmptyState
          title="尚未运行语义或收敛分析"
          description="点击上方按钮发起分析（发送前将先展示明文确认框），或在下方加载历史已保存报告。"
        />
      )}

      {/* Saved Reports Archive */}
      {savedReports.length > 0 && (
        <div className="data-table-wrap">
          <div
            style={{
              padding: "10px 14px",
              fontWeight: 600,
              borderBottom: "1px solid var(--border-subtle)",
            }}
          >
            本地历史报告 ({savedReports.length})
          </div>
          <table className="data-table">
            <thead>
              <tr>
                <th>生成时间</th>
                <th>分析类型</th>
                <th>项目 / 会话</th>
                <th>推理模型</th>
                <th>操作</th>
              </tr>
            </thead>
            <tbody>
              {savedReports.map((r) => {
                const id = String(r.id ?? "");
                const isSelected = Boolean(activeSaved && activeSaved.id === id);
                return (
                  <tr
                    key={id}
                    style={{
                      background: isSelected ? "var(--bg-active)" : undefined,
                    }}
                  >
                    <td className="tcer-num">
                      {fmtSavedTime(r.created_at)}
                    </td>
                    <td>
                      <Badge
                        tone={r.engine === "typesafe" || r.kind === "dynamics" ? "orch" : "native"}
                      >
                        {reportKindLabel(String(r.kind ?? "report"))}
                      </Badge>
                    </td>
                    <td>
                      {String(r.project ?? "")}
                      {r.session_title || r.title
                        ? ` / ${String(r.session_title ?? r.title)}`
                        : ""}
                    </td>
                    <td className="tcer-mono">{String(r.model ?? "-")}</td>
                    <td>
                      <div style={{ display: "flex", gap: 6 }}>
                        <button
                          type="button"
                          className={`btn btn-sm ${isSelected ? "btn-primary" : ""}`}
                          onClick={() => setActiveSaved(r)}
                        >
                          {isSelected ? "当前展示中" : "加载报告"}
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm btn-danger"
                          onClick={async () => {
                            const next =
                              await desktopApi.deleteSavedLlmReport(id);
                            setSavedReports(next);
                            if (activeSaved && activeSaved.id === id) {
                              setActiveSaved(next[0] ?? null);
                            }
                          }}
                        >
                          删除
                        </button>
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      {/* Outbound Confirmation Gate Modal */}
      <OutboundConfirmModal
        open={pendingTask !== null}
        task={pendingTask ?? ""}
        sessionIndex={sessionIndex}
        onClose={() => setPendingTask(null)}
        onCompleted={(res) => {
          setActiveSaved(null);
          setLatestResult(res);
          setTsUsage(res.typesafe_usage);
          setTsCost(res.typesafe_cost_usd);
          refreshSaved(false);
        }}
      />

      {/* LLM & TypeSafe Config Drawer */}
      <Drawer
        open={configOpen}
        title="外部模型与 TypeSafe Jev 接口配置"
        onClose={() => setConfigOpen(false)}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>OpenAI 兼容服务地址</span>
            <input
              type="text"
              className="input"
              placeholder="例如 https://api.openai.com/v1"
              value={cfg.base_url}
              onChange={(e) => setCfg({ ...cfg, base_url: e.target.value })}
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>接口密钥</span>
            <input
              type="password"
              className="input"
              placeholder="sk-..."
              value={cfg.api_key}
              onChange={(e) => setCfg({ ...cfg, api_key: e.target.value })}
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>推理模型名称</span>
            <input
              type="text"
              className="input"
              placeholder="例如 gpt-4.1 / claude-sonnet-4-6 / deepseek-reasoner"
              value={cfg.model}
              onChange={(e) => setCfg({ ...cfg, model: e.target.value })}
            />
          </label>

          <hr
            style={{
              border: "none",
              borderTop: "1px solid var(--border-subtle)",
              width: "100%",
            }}
          />

          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>TypeSafe Jev 服务地址</span>
            <input
              type="text"
              className="input"
              value={cfg.typesafe_base_url}
              onChange={(e) =>
                setCfg({ ...cfg, typesafe_base_url: e.target.value })
              }
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>TypeSafe 接口密钥</span>
            <input
              type="password"
              className="input"
              value={cfg.typesafe_key}
              onChange={(e) => setCfg({ ...cfg, typesafe_key: e.target.value })}
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>TypeSafe Jev 模型</span>
            <input
              type="text"
              className="input"
              value={cfg.typesafe_model}
              onChange={(e) =>
                setCfg({ ...cfg, typesafe_model: e.target.value })
              }
            />
          </label>

          {connMsg && (
            <div
              className="card"
              style={{ fontSize: 12, color: "var(--fg-secondary)" }}
            >
              {connMsg}
            </div>
          )}

          <div style={{ display: "flex", gap: 8 }}>
            <button
              type="button"
              className="btn"
              disabled={testingConn}
              onClick={handleTestConn}
            >
              {testingConn ? "测试中…" : "测试接口连通性"}
            </button>
            <button
              type="button"
              className="btn btn-primary"
              onClick={handleSaveCfg}
            >
              保存本地配置
            </button>
          </div>
        </div>
      </Drawer>
    </div>
  );
}

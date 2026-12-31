import { useEffect, useLayoutEffect, useMemo, useState } from "react";
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  GitCommit,
  Sparkles,
} from "lucide-react";
import {
  Badge,
  CodeBlock,
  CopyButton,
  EmptyState,
  MarkdownBlock,
  Modal,
  WaddingtonPhasePortrait,
  notifyToast,
  type AnalyzedProjectDto,
  type ReportEnvelopeDto,
} from "@tcer/ui";
import {
  desktopApi,
  type ExecutedOutboundResultDto,
  type LlmPrefs,
  type PreparedOutboundRequestDto,
  type TypesafeUsageStats,
} from "../ipc";
import { UpdateSpinnerIcon } from "../sidebarTree";

function singularityKindLabel(raw: string): string {
  switch ((raw || "").toLowerCase()) {
    case "error_burst":
    case "error_spike":
    case "errors":
      return "报错激增";
    case "heavy_rewrite":
    case "churn_spike":
    case "rework":
      return "密集重写";
    case "cost_spike":
      return "成本尖峰";
    case "compaction":
      return "上下文压缩";
    case "pivot":
    case "user_correction":
    case "correction":
      return "意图转向";
    case "verification":
    case "closure":
      return "验证收口";
    case "anchor":
    case "opening":
      return "初始锚定";
    default:
      return /[\u4e00-\u9fff]/.test(raw) ? raw : "关键转折";
  }
}

function splitFilePath(fullPath: string): { file: string; dir: string | null } {
  const norm = (fullPath || "").replace(/\\/g, "/");
  const idx = norm.lastIndexOf("/");
  if (idx < 0) return { file: norm || "-", dir: null };
  return {
    file: norm.slice(idx + 1) || norm,
    dir: norm.slice(0, idx) || null,
  };
}

export function ToolActivitySection({
  project,
  activeEnvelope,
  isAggregate,
}: {
  project: AnalyzedProjectDto;
  activeEnvelope: ReportEnvelopeDto;
  isAggregate: boolean;
}) {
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
  const totalToolErrors = useMemo(
    () => toolRows.reduce((acc, r) => acc + r.errors, 0),
    [toolRows],
  );
  const maxToolCalls = toolRows[0]?.count || 1;

  const topHotspots = useMemo(
    () => (project.file_hotspots || []).slice(0, 15),
    [project.file_hotspots],
  );
  const maxHotspotOps = useMemo(
    () => Math.max(1, ...topHotspots.map((fh) => fh.ops || 0)),
    [topHotspots],
  );
  const highChurnFileCount = useMemo(
    () =>
      (project.file_hotspots || []).filter((fh) => fh.churn_sessions > 0).length,
    [project.file_hotspots],
  );

  // Active single-session edited files & self-rework counts
  const sessionEditedFiles = useMemo(() => {
    const ftd = activeEnvelope.report.files_touched_details || {};
    const churn = activeEnvelope.report.high_churn_details || {};
    return Object.entries(ftd)
      .map(([path, ops]) => ({
        path,
        ops: Number(ops || 0),
        churnCount: Number(churn[path] || 0),
      }))
      .sort((a, b) => b.ops - a.ops || a.path.localeCompare(b.path));
  }, [
    activeEnvelope.report.files_touched_details,
    activeEnvelope.report.high_churn_details,
  ]);

  const maxSessionFileOps = useMemo(
    () => Math.max(1, ...sessionEditedFiles.map((f) => f.ops || 0)),
    [sessionEditedFiles],
  );

  const sessionChurnFileCount = useMemo(
    () => sessionEditedFiles.filter((f) => f.churnCount > 0).length,
    [sessionEditedFiles],
  );

  const editedFileTotalCount = isAggregate
    ? (project.file_hotspots || []).length
    : Math.max(
        sessionEditedFiles.length,
        activeEnvelope.report.files_touched || 0,
      );
  const editedHighChurnCount = isAggregate
    ? highChurnFileCount
    : Math.max(
        sessionChurnFileCount,
        activeEnvelope.report.high_churn_file_count || 0,
      );

  const tp = isAggregate ? project.tool_profile : activeEnvelope.tool_profile;
  const hasExtensions =
    (tp?.skills?.length ?? 0) > 0 ||
    (tp?.agents?.length ?? 0) > 0 ||
    (tp?.mcp?.length ?? 0) > 0;

  const errRateText =
    totalToolCalls > 0
      ? `${((totalToolErrors / totalToolCalls) * 100).toFixed(1)}%`
      : "-";

  return (
    <section className="t3-tools-stage" aria-label="工具与文件">
      <h3 className="card-title">工具与文件</h3>
      {/* Quiet Borderless Empirical KPI Strip */}
      <div className="obs-kpi-strip">
        <div className="obs-kpi-tile">
          <div className="obs-kpi-head">
            <span className="obs-kpi-label">工具调用</span>
          </div>
          <div className="obs-kpi-val metric-basic tcer-num">
            {totalToolCalls.toLocaleString()}
          </div>
          <div className="obs-kpi-foot">
            <span className="tcer-num">{toolRows.length} 种工具</span>
          </div>
        </div>

        <div className="obs-kpi-tile">
          <div className="obs-kpi-head">
            <span className="obs-kpi-label">调用失败</span>
          </div>
          <div
            className="obs-kpi-val metric-basic tcer-num"
            style={totalToolErrors > 0 ? { color: "#fca5a5" } : undefined}
          >
            {totalToolErrors.toLocaleString()}
          </div>
          <div className="obs-kpi-foot">
            <span className="tcer-num">失败率 {errRateText}</span>
          </div>
        </div>

        <div className="obs-kpi-tile">
          <div className="obs-kpi-head">
            <span className="obs-kpi-label">编辑文件</span>
          </div>
          <div className="obs-kpi-val metric-basic tcer-num">
            {editedFileTotalCount.toLocaleString()}
          </div>
          <div className="obs-kpi-foot">
            <span className="tcer-num">高返工 {editedHighChurnCount} 个</span>
          </div>
        </div>

        <div className="obs-kpi-tile">
          <div className="obs-kpi-head">
            <span className="obs-kpi-label">扩展种类</span>
          </div>
          <div className="obs-kpi-val metric-basic tcer-num">
            {(
              (tp?.skills?.length ?? 0) +
              (tp?.agents?.length ?? 0) +
              (tp?.mcp?.length ?? 0)
            ).toLocaleString()}
          </div>
          <div className="obs-kpi-foot tcer-num">
            <span>技能 {tp?.skills?.length ?? 0}</span>
            <span>子代理 {tp?.agents?.length ?? 0}</span>
            <span>外部 {tp?.mcp?.length ?? 0}</span>
          </div>
        </div>
      </div>

      {/* Tool Call & Failure Distribution */}
      <div className="obs-quiet-table-shell obs-quiet-table">
        <div className="obs-quiet-table-head">
          <span
            style={{
              fontSize: 13.5,
              fontWeight: 600,
              color: "var(--fg-white)",
            }}
          >
            工具调用与失败分布
          </span>
          <span
            className="tcer-num"
            style={{ fontSize: 12, color: "var(--fg-muted)" }}
          >
            共 {toolRows.length} 种，{totalToolCalls.toLocaleString()} 次
          </span>
        </div>

        {toolRows.length === 0 ? (
          <div
            style={{
              padding: "18px 2px",
              fontSize: 12.5,
              color: "var(--fg-muted)",
            }}
          >
            当前范围内暂无工具调用记录。
          </div>
        ) : (
          <table
            className="data-table"
            style={{ width: "100%", tableLayout: "fixed" }}
          >
            <thead>
              <tr>
                <th style={{ whiteSpace: "nowrap" }}>工具名称</th>
                <th
                  className="num"
                  style={{ width: 200, whiteSpace: "nowrap" }}
                >
                  调用次数
                </th>
                <th
                  className="num"
                  style={{ width: 84, whiteSpace: "nowrap" }}
                >
                  占比
                </th>
                <th
                  className="num"
                  style={{ width: 110, whiteSpace: "nowrap" }}
                >
                  失败次数
                </th>
              </tr>
            </thead>
            <tbody>
              {toolRows.map((row) => {
                const pct = Math.min(
                  100,
                  Math.max(2, (row.count / maxToolCalls) * 100),
                );
                const errShareWithinBar =
                  row.count > 0
                    ? Math.min(100, (row.errors / row.count) * 100)
                    : 0;
                const shareOfAll =
                  totalToolCalls > 0
                    ? `${((row.count / totalToolCalls) * 100).toFixed(1)}%`
                    : "-";
                return (
                  <tr
                    key={row.name}
                    title={`${row.name}：调用 ${row.count} 次（占 ${shareOfAll}），失败 ${row.errors} 次`}
                  >
                    <td
                      className="tcer-mono"
                      style={{
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                        color: "var(--fg-primary)",
                      }}
                    >
                      {row.name}
                    </td>
                    <td
                      className="num tcer-num"
                      style={{ whiteSpace: "nowrap" }}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "flex-end",
                          gap: 10,
                        }}
                      >
                        <div
                          style={{
                            width: 96,
                            height: 4,
                            borderRadius: 999,
                            background: "rgba(255, 255, 255, 0.06)",
                            overflow: "hidden",
                            flexShrink: 0,
                          }}
                        >
                          <div
                            style={{
                              width: `${pct}%`,
                              height: "100%",
                              display: "flex",
                              borderRadius: 999,
                              overflow: "hidden",
                            }}
                          >
                            <div
                              style={{
                                width: `${100 - errShareWithinBar}%`,
                                background: "rgba(244, 244, 245, 0.72)",
                              }}
                            />
                            {errShareWithinBar > 0 && (
                              <div
                                style={{
                                  width: `${errShareWithinBar}%`,
                                  background: "#ef4444",
                                }}
                              />
                            )}
                          </div>
                        </div>
                        <span
                          style={{
                            minWidth: 46,
                            textAlign: "right",
                            color: "var(--fg-primary)",
                          }}
                        >
                          {row.count.toLocaleString()}
                        </span>
                      </div>
                    </td>
                    <td
                      className="num tcer-num"
                      style={{
                        whiteSpace: "nowrap",
                        color: "var(--fg-muted)",
                      }}
                    >
                      {shareOfAll}
                    </td>
                    <td
                      className="num tcer-num"
                      style={{
                        whiteSpace: "nowrap",
                        color: row.errors > 0 ? "#fca5a5" : "var(--fg-muted)",
                      }}
                    >
                      {row.errors > 0 && row.count > 0 ? (
                        <span>
                          <span>{row.errors}</span>
                          <span
                            style={{
                              marginLeft: 6,
                              fontSize: 11,
                              color: "var(--fg-muted)",
                            }}
                          >
                            {Math.round((row.errors / row.count) * 100)}%
                          </span>
                        </span>
                      ) : (
                        "0"
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      {/* Edited Files (Single-Session Scoped) OR Project Top-15 File Hotspots */}
      <div className="obs-quiet-table-shell obs-quiet-table">
        <div className="obs-quiet-table-head">
          <div style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
            <span
              style={{
                fontSize: 13.5,
                fontWeight: 600,
                color: "var(--fg-white)",
              }}
            >
              {isAggregate ? "热点编辑文件" : "本会话编辑文件"}
            </span>
            <Badge tone="neutral">{editedFileTotalCount}</Badge>
          </div>
          <span
            className="tcer-num"
            style={{ fontSize: 11.5, color: "var(--fg-muted)" }}
          >
            {isAggregate
              ? `展示前 ${topHotspots.length} 项，项目共 ${(project.file_hotspots || []).length} 个文件`
              : `共编辑 ${sessionEditedFiles.length} 个文件`}
          </span>
        </div>

        {isAggregate ? (
          topHotspots.length === 0 ? (
            <div
              style={{
                padding: "18px 2px",
                fontSize: 12.5,
                color: "var(--fg-muted)",
              }}
            >
              当前范围内暂无文件编辑记录。
            </div>
          ) : (
            <table
              className="data-table"
              style={{ width: "100%", tableLayout: "fixed" }}
            >
              <thead>
                <tr>
                  <th style={{ whiteSpace: "nowrap" }}>文件路径</th>
                  <th
                    className="num"
                    style={{ width: 80, whiteSpace: "nowrap" }}
                  >
                    会话数
                  </th>
                  <th
                    className="num"
                    style={{ width: 164, whiteSpace: "nowrap" }}
                  >
                    编辑次数
                  </th>
                  <th
                    className="num"
                    style={{ width: 84, whiteSpace: "nowrap" }}
                    title="单会话内反复修改 ≥3 次的高返工会话数"
                  >
                    高返工
                  </th>
                </tr>
              </thead>
              <tbody>
                {topHotspots.map((fh) => {
                  const parts = splitFilePath(fh.path);
                  const pct = Math.min(
                    100,
                    Math.max(3, (fh.ops / maxHotspotOps) * 100),
                  );
                  const hasChurn = fh.churn_sessions > 0;
                  return (
                    <tr key={fh.path} title={fh.path}>
                      <td
                        style={{
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        <div
                          className="tcer-mono"
                          style={{
                            fontSize: 12,
                            fontWeight: 550,
                            color: "var(--fg-primary)",
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {parts.file}
                        </div>
                        {parts.dir && (
                          <div
                            className="tcer-mono"
                            style={{
                              fontSize: 10.5,
                              color: "var(--fg-muted)",
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                            }}
                          >
                            {parts.dir}
                          </div>
                        )}
                      </td>
                      <td
                        className="num tcer-num"
                        style={{
                          whiteSpace: "nowrap",
                          color: "var(--fg-secondary)",
                        }}
                      >
                        {fh.sessions}
                      </td>
                      <td
                        className="num tcer-num"
                        style={{ whiteSpace: "nowrap" }}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "flex-end",
                            gap: 9,
                          }}
                        >
                          <div
                            style={{
                              width: 72,
                              height: 4,
                              borderRadius: 999,
                              background: "rgba(255, 255, 255, 0.06)",
                              overflow: "hidden",
                              flexShrink: 0,
                            }}
                          >
                            <div
                              style={{
                                width: `${pct}%`,
                                height: "100%",
                                borderRadius: 999,
                                background: hasChurn
                                  ? "#eab308"
                                  : "rgba(244, 244, 245, 0.65)",
                              }}
                            />
                          </div>
                          <span
                            style={{
                              minWidth: 32,
                              textAlign: "right",
                              color: "var(--fg-primary)",
                            }}
                          >
                            {fh.ops}
                          </span>
                        </div>
                      </td>
                      <td
                        className="num tcer-num"
                        style={{
                          whiteSpace: "nowrap",
                          color: hasChurn ? "#fca5a5" : "var(--fg-muted)",
                        }}
                      >
                        {fh.churn_sessions}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )
        ) : sessionEditedFiles.length === 0 ? (
          <div
            style={{
              padding: "18px 2px",
              fontSize: 12.5,
              color: "var(--fg-muted)",
            }}
          >
            当前会话暂无文件编辑记录。
          </div>
        ) : (
          <table
            className="data-table"
            style={{ width: "100%", tableLayout: "fixed" }}
          >
            <thead>
              <tr>
                <th style={{ whiteSpace: "nowrap" }}>文件路径</th>
                <th
                  className="num"
                  style={{ width: 176, whiteSpace: "nowrap" }}
                >
                  编辑次数
                </th>
                <th
                  className="num"
                  style={{ width: 100, whiteSpace: "nowrap" }}
                  title="本会话内对该文件先写后又自我删改或重写的次数"
                >
                  自返工
                </th>
              </tr>
            </thead>
            <tbody>
              {sessionEditedFiles.map((f) => {
                const parts = splitFilePath(f.path);
                const pct = Math.min(
                  100,
                  Math.max(3, (f.ops / maxSessionFileOps) * 100),
                );
                const hasChurn = f.churnCount > 0;
                return (
                  <tr key={f.path} title={f.path}>
                    <td
                      style={{
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                    >
                      <div
                        className="tcer-mono"
                        style={{
                          fontSize: 12,
                          fontWeight: 550,
                          color: "var(--fg-primary)",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {parts.file}
                      </div>
                      {parts.dir && (
                        <div
                          className="tcer-mono"
                          style={{
                            fontSize: 10.5,
                            color: "var(--fg-muted)",
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {parts.dir}
                        </div>
                      )}
                    </td>
                    <td
                      className="num tcer-num"
                      style={{ whiteSpace: "nowrap" }}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "flex-end",
                          gap: 9,
                        }}
                      >
                        <div
                          style={{
                            width: 80,
                            height: 4,
                            borderRadius: 999,
                            background: "rgba(255, 255, 255, 0.06)",
                            overflow: "hidden",
                            flexShrink: 0,
                          }}
                        >
                          <div
                            style={{
                              width: `${pct}%`,
                              height: "100%",
                              borderRadius: 999,
                              background: hasChurn
                                ? "#eab308"
                                : "rgba(244, 244, 245, 0.65)",
                            }}
                          />
                        </div>
                        <span
                          style={{
                            minWidth: 32,
                            textAlign: "right",
                            color: "var(--fg-primary)",
                          }}
                        >
                          {f.ops}
                        </span>
                      </div>
                    </td>
                    <td
                      className="num tcer-num"
                      style={{
                        whiteSpace: "nowrap",
                        color: hasChurn ? "#eab308" : "var(--fg-muted)",
                      }}
                    >
                      {hasChurn ? f.churnCount : "0"}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      {/* Skills / Subagents / MCP Extension Usage */}
      {hasExtensions && tp && (
        <div className="obs-quiet-table-shell">
          <div className="obs-quiet-table-head">
            <span
              style={{
                fontSize: 13.5,
                fontWeight: 600,
                color: "var(--fg-white)",
              }}
            >
              技能、子代理与外部扩展
            </span>
          </div>
          <div
            style={{
              display: "flex",
              gap: 8,
              flexWrap: "wrap",
              paddingTop: 12,
            }}
          >
            {tp.skills.map(([name, cnt]) => (
              <span
                key={`skill-${name}`}
                className="tcer-mono tcer-num"
                style={{
                  fontSize: 11.5,
                  padding: "3px 8px",
                  borderRadius: 6,
                  background: "var(--bg-2)",
                  border: "1px solid var(--border-subtle)",
                  color: "var(--fg-secondary)",
                }}
              >
                技能 {name} × {cnt}
              </span>
            ))}
            {tp.agents.map(([name, cnt]) => (
              <span
                key={`agent-${name}`}
                className="tcer-mono tcer-num"
                style={{
                  fontSize: 11.5,
                  padding: "3px 8px",
                  borderRadius: 6,
                  background: "var(--bg-2)",
                  border: "1px solid var(--border-subtle)",
                  color: "var(--fg-secondary)",
                }}
              >
                子代理 {name} × {cnt}
              </span>
            ))}
            {tp.mcp.map(([name, cnt]) => (
              <span
                key={`mcp-${name}`}
                className="tcer-mono tcer-num"
                style={{
                  fontSize: 11.5,
                  padding: "3px 8px",
                  borderRadius: 6,
                  background: "var(--bg-2)",
                  border: "1px solid var(--border-subtle)",
                  color: "var(--fg-secondary)",
                }}
              >
                外部 {name} × {cnt}
              </span>
            ))}
          </div>
        </div>
      )}
    </section>
  );
}

/**
 * Shared LLM & TypeSafe Jev configuration form used inside Global Settings.
 */
export function LlmConfigForm({
  initialPrefs,
  onSaved,
}: {
  initialPrefs: LlmPrefs;
  onSaved?: (saved: LlmPrefs) => void;
}) {
  const [cfg, setCfg] = useState<LlmPrefs>(initialPrefs);
  const [saving, setSaving] = useState(false);
  const [testingConn, setTestingConn] = useState(false);
  const [connMsg, setConnMsg] = useState<{
    tone: "ok" | "err" | "info";
    text: string;
  } | null>(null);

  useEffect(() => {
    setCfg(initialPrefs);
  }, [initialPrefs]);

  const llmConfigured = Boolean(cfg.base_url.trim() && cfg.model.trim());
  const typesafeConfigured = Boolean(cfg.typesafe_key.trim());

  const handleSaveCfg = async () => {
    setSaving(true);
    setConnMsg(null);
    try {
      const saved = await desktopApi.saveLlmConfig(cfg);
      setCfg(saved);
      onSaved?.(saved);
      setConnMsg({ tone: "ok", text: "配置已保存至本地配置文件" });
      notifyToast("模型接口配置已保存", "success");
    } catch (err) {
      setConnMsg({ tone: "err", text: `保存失败：${String(err)}` });
    } finally {
      setSaving(false);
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
      setConnMsg({ tone: "ok", text: `连接成功：${reply}` });
    } catch (err) {
      setConnMsg({ tone: "err", text: `连接失败：${String(err)}` });
    } finally {
      setTestingConn(false);
    }
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          flexWrap: "wrap",
        }}
      >
        <div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
          用于工作周报 AI 总结与会话收敛分析；外发前始终弹出明文确认框。
        </div>
        <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
          <Badge tone={llmConfigured ? "success" : "warn"}>
            {llmConfigured ? `外部模型：${cfg.model.trim()}` : "外部模型未配置"}
          </Badge>
          {typesafeConfigured && <Badge tone="orch">TypeSafe Jev 已配置</Badge>}
        </div>
      </div>

      <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <div style={{ fontSize: 12.5, fontWeight: 600, color: "var(--fg-white)" }}>
          OpenAI 兼容模型接口（周报总结 / 收敛诊断）
        </div>
        <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12.5 }}>
          <span style={{ color: "var(--fg-secondary)" }}>服务地址</span>
          <input
            type="text"
            className="input"
            placeholder="例如 https://api.openai.com/v1"
            value={cfg.base_url}
            onChange={(e) => setCfg({ ...cfg, base_url: e.target.value })}
          />
        </label>
        <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12.5 }}>
          <span style={{ color: "var(--fg-secondary)" }}>接口密钥</span>
          <input
            type="password"
            className="input"
            placeholder="sk-..."
            value={cfg.api_key}
            onChange={(e) => setCfg({ ...cfg, api_key: e.target.value })}
          />
        </label>
        <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12.5 }}>
          <span style={{ color: "var(--fg-secondary)" }}>推理模型名称</span>
          <input
            type="text"
            className="input"
            placeholder="例如 gpt-5.4 / claude-sonnet-4-6 / deepseek-reasoner"
            value={cfg.model}
            onChange={(e) => setCfg({ ...cfg, model: e.target.value })}
          />
        </label>
      </div>

      <hr
        style={{
          border: "none",
          borderTop: "1px solid var(--border-subtle)",
          width: "100%",
          margin: 0,
        }}
      />

      <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <div style={{ fontSize: 12.5, fontWeight: 600, color: "var(--fg-white)" }}>
          TypeSafe Jev 接口（可选 · 双阶段复核）
        </div>
        <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12.5 }}>
          <span style={{ color: "var(--fg-secondary)" }}>TypeSafe Jev 服务地址</span>
          <input
            type="text"
            className="input"
            value={cfg.typesafe_base_url}
            onChange={(e) =>
              setCfg({ ...cfg, typesafe_base_url: e.target.value })
            }
          />
        </label>
        <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12.5 }}>
          <span style={{ color: "var(--fg-secondary)" }}>TypeSafe 接口密钥</span>
          <input
            type="password"
            className="input"
            placeholder="可选，未填写时不影响周报总结"
            value={cfg.typesafe_key}
            onChange={(e) => setCfg({ ...cfg, typesafe_key: e.target.value })}
          />
        </label>
        <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12.5 }}>
          <span style={{ color: "var(--fg-secondary)" }}>TypeSafe Jev 模型</span>
          <input
            type="text"
            className="input"
            value={cfg.typesafe_model}
            onChange={(e) =>
              setCfg({ ...cfg, typesafe_model: e.target.value })
            }
          />
        </label>
      </div>

      {connMsg && (
        <div
          className="card"
          style={{
            fontSize: 12,
            borderColor:
              connMsg.tone === "err"
                ? "rgba(239, 68, 68, 0.45)"
                : connMsg.tone === "ok"
                  ? "rgba(34, 197, 94, 0.4)"
                  : undefined,
            color:
              connMsg.tone === "err"
                ? "#fca5a5"
                : connMsg.tone === "ok"
                  ? "#86efac"
                  : "var(--fg-secondary)",
          }}
        >
          {connMsg.text}
        </div>
      )}

      <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
        <button
          type="button"
          className="btn"
          disabled={testingConn || !llmConfigured}
          onClick={handleTestConn}
        >
          {testingConn ? "测试中…" : "测试接口连通性"}
        </button>
        <button
          type="button"
          className="btn btn-primary"
          disabled={saving}
          onClick={handleSaveCfg}
        >
          {saving ? "保存中…" : "保存本地配置"}
        </button>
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
  configVersion = 0,
  waitingForData = false,
  waitingMessage,
  onConfirmedStart,
  onClose,
  onCompleted,
}: {
  open: boolean;
  task: string;
  sessionIndex: number | null;
  inputText?: string | null;
  configVersion?: number;
  waitingForData?: boolean;
  waitingMessage?: string;
  onConfirmedStart?: (req: {
    prepared: PreparedOutboundRequestDto | null;
    scopes: string[];
    detail: string;
  }) => void;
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

  useLayoutEffect(() => {
    setPrepared(null);
    if (!open || !task || waitingForData) {
      setLoadingPrep(false);
      return;
    }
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
  }, [
    open,
    task,
    sessionIndex,
    scopes.join(","),
    detail,
    inputText,
    configVersion,
    waitingForData,
  ]);

  const toggleScope = (k: string) => {
    setScopes((prev) => {
      if (prev.includes(k)) {
        if (prev.length <= 1) return prev;
        return prev.filter((x) => x !== k);
      }
      return [...prev, k];
    });
  };

  const canInstantBackgroundConfirm =
    Boolean(onConfirmedStart) &&
    !sending &&
    (!prepared || prepared.warnings.length === 0);

  const handleConfirmSend = async () => {
    if (onConfirmedStart) {
      if (!canInstantBackgroundConfirm) return;
      const snap = prepared;
      onClose();
      onConfirmedStart({ prepared: snap, scopes: [...scopes], detail });
      return;
    }
    if (
      sending ||
      waitingForData ||
      loadingPrep ||
      !prepared?.payload_sha256 ||
      prepared.warnings.length
    ) {
      return;
    }
    setSending(true);
    setError(null);
    try {
      const res = await desktopApi.executeConfirmedLlm({
        confirmed: true,
        expectedSha256: prepared.payload_sha256,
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
      title="确认外发内容"
      className="outbound-review"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>
            取消
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={
              onConfirmedStart
                ? !canInstantBackgroundConfirm
                : sending ||
                  waitingForData ||
                  loadingPrep ||
                  !prepared?.payload_sha256 ||
                  prepared.warnings.length > 0
            }
            onClick={handleConfirmSend}
          >
            {sending
              ? "正在请求远端模型…"
              : onConfirmedStart && (waitingForData || loadingPrep || !prepared)
                ? "立即后台准备并发送"
                : "我已核对内容，确认发送"}
          </button>
        </>
      }
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div className="outbound-note">
          确认后，TCER 会将下方明文发送到你配置的模型接口。请核对目标地址、发送范围和完整内容。
        </div>

        {(task === "convergence" ||
          task === "dynamics" ||
          task === "jev_cascade" ||
          task === "weekly") && (
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 12,
              flexWrap: "wrap",
            }}
          >
            <div className="page-actions">
              <span className="page-caption">
                发送范围
              </span>
              {(task === "weekly"
                ? [
                    ["metrics", "概览与变更文件"],
                    ["dialog", "提问与 AI 进展回复"],
                    ["tools", "关键命令与工具结果"],
                  ]
                : [
                    ["metrics", "指标与时序摘要"],
                    ["dialog", "用户与 AI 对话"],
                    ["tools", "工具调用与反馈"],
                  ]
              ).map(([k, lbl]) => (
                <label
                  key={k}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 5,
                    fontSize: "var(--text-sm)",
                    cursor: "pointer",
                  }}
                >
                  <input
                    type="checkbox"
                    disabled={sending}
                    checked={scopes.includes(k)}
                    onChange={() => toggleScope(k)}
                  />
                  {lbl}
                </label>
              ))}
            </div>

            <select
              className="select"
              disabled={sending}
              aria-label="采样密度"
              value={detail}
              onChange={(e) => setDetail(e.target.value)}
            >
              <option value="standard">
                {task === "weekly" ? "内容详略：精简摘要" : "采样密度：标准采样"}
              </option>
              <option value="rich">
                {task === "weekly" ? "内容详略：详尽回顾" : "采样密度：详尽采样"}
              </option>
              <option value="full">
                {task === "weekly" ? "内容详略：全量详情" : "采样密度：全量采样"}
              </option>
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

        {waitingForData || loadingPrep ? (
          <div
            style={{
              padding: "20px 16px",
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              justifyContent: "center",
              gap: 8,
              color: "var(--fg-secondary)",
              fontSize: 13,
              textAlign: "center",
            }}
          >
            <div style={{ display: "inline-flex", alignItems: "center", gap: 9 }}>
              <UpdateSpinnerIcon size={15} />
              <span>
                {waitingForData
                  ? waitingMessage || "正在收集本地会话数据，完成后自动准备外发明文…"
                  : "正在本地组装外发提示词并估算 Token…"}
              </span>
            </div>
            {onConfirmedStart && (
              <span style={{ fontSize: 12, color: "var(--fg-muted)" }}>
                无需等待，可直接点击下方「立即后台准备并发送」，后续步骤自动在后台执行并实时流式展示进度。
              </span>
            )}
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
                    display: "flex",
                    alignItems: "flex-start",
                    gap: 8,
                  }}
                >
                  <AlertTriangle
                    size={15}
                    style={{ flexShrink: 0, color: "#f59e0b", marginTop: 2 }}
                  />
                  <span>{w}</span>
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
                      <th>发送内容</th>
                      <td>{prepared.scope_summary === "full"
                        ? "指标、对话和工具调用"
                        : prepared.scope_summary === "dialog"
                          ? "指标和对话"
                          : prepared.scope_summary === "metrics" ? "指标" : prepared.scope_summary}</td>
                      <th>预估输入规模</th>
                      <td className="tcer-num">
                        ≈ {prepared.estimated_tokens.toLocaleString()} Token
                      </td>
                    </tr>
                  </tbody>
                </table>
              </div>

              <CodeBlock
                defaultWrap
                title="系统指令明文"
                code={prepared.system_prompt}
                maxHeight={150}
              />
              <CodeBlock
                defaultWrap
                title="发送内容明文"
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

interface OfflineSingularity {
  turn: number;
  userTurn: number | null;
  kind: string;
  toolCalls: number;
  toolErrors: number;
  locAdded: number;
  locDeleted: number;
}

interface OfflineConvergenceSummary {
  initialPrompt: string;
  totalUserMessages: number;
  totalTurns: number;
  finalNetLoc: number;
  verificationPerformed: boolean;
  exitClean: boolean;
  totalTokens: number;
  toolErrors: number;
  reworkDeletedLoc: number;
  churnRate: number;
  singularities: OfflineSingularity[];
  verdictLabel: string;
  verdictTone: "success" | "orch" | "warn" | "danger";
}

function parseOfflineTopologyPayload(
  rawJson: string,
): OfflineConvergenceSummary | null {
  try {
    const parsed = JSON.parse(rawJson) as Record<string, unknown>;
    const st = parsed?.pass1_state as Record<string, unknown> | undefined;
    if (!st || typeof st !== "object") return null;

    const intent = (st.intent_specification || {}) as Record<string, unknown>;
    const term = (st.terminal_deliverable || {}) as Record<string, unknown>;
    const diss = (st.thermodynamic_dissipation || {}) as Record<
      string,
      unknown
    >;
    const seq = Array.isArray(st.control_sequence) ? st.control_sequence : [];

    const initialPrompt = String(intent.initial_prompt ?? "").trim();
    const totalUserMessages = Number(intent.total_user_messages ?? 0);
    const totalTurns = Number(term.total_turns ?? 0);
    const finalNetLoc = Number(term.final_net_loc ?? 0);
    const verificationPerformed = Boolean(term.verification_performed);
    const exitClean = Boolean(term.exit_clean);
    const totalTokens = Number(diss.total_tokens ?? 0);
    const toolErrors = Number(diss.tool_errors ?? 0);
    const reworkDeletedLoc = Number(diss.rework_deleted_loc ?? 0);
    const churnRate = Number(diss.churn_rate ?? 0);

    const singularities: OfflineSingularity[] = seq
      .map((item): OfflineSingularity | null => {
        if (!item || typeof item !== "object") return null;
        const o = item as Record<string, unknown>;
        return {
          turn: Number(o.turn ?? 1),
          userTurn:
            o.user_turn !== undefined && o.user_turn !== null
              ? Number(o.user_turn)
              : null,
          kind: String(o.phase_kind ?? ""),
          toolCalls: Number(o.tool_calls ?? 0),
          toolErrors: Number(o.tool_errors ?? 0),
          locAdded: Number(o.loc_added ?? 0),
          locDeleted: Number(o.loc_deleted ?? 0),
        };
      })
      .filter((x): x is OfflineSingularity => x !== null);

    let verdictLabel = "平稳闭环收敛";
    let verdictTone: "success" | "orch" | "warn" | "danger" = "success";
    if (!exitClean && toolErrors >= 3) {
      verdictLabel = "末轮受阻待排查";
      verdictTone = "danger";
    } else if (churnRate >= 0.35) {
      verdictLabel = "高耗散返工收敛";
      verdictTone = "warn";
    } else if (singularities.length >= 3 || toolErrors >= 2) {
      verdictLabel = "曲折破局收敛";
      verdictTone = "orch";
    } else if (!verificationPerformed && finalNetLoc > 0) {
      verdictLabel = "已交付待补验证";
      verdictTone = "warn";
    }

    return {
      initialPrompt,
      totalUserMessages,
      totalTurns,
      finalNetLoc,
      verificationPerformed,
      exitClean,
      totalTokens,
      toolErrors,
      reworkDeletedLoc,
      churnRate,
      singularities,
      verdictLabel,
      verdictTone,
    };
  } catch {
    return null;
  }
}

export function SemanticsAndDynamicsPanel({
  sessionIndex,
  initialTypesafeUsage,
  initialTypesafeCost,
  configVersion = 0,
}: {
  sessionIndex: number | null;
  initialTypesafeUsage: TypesafeUsageStats;
  initialTypesafeCost: number;
  configVersion?: number;
}) {
  const [cacheNotice, setCacheNotice] = useState<string | null>(null);

  const [pendingTask, setPendingTask] = useState<string | null>(null);
  const [latestResult, setLatestResult] =
    useState<ExecutedOutboundResultDto | null>(null);
  const [offlineSummary, setOfflineSummary] =
    useState<OfflineConvergenceSummary | null>(null);
  const [tsUsage, setTsUsage] =
    useState<TypesafeUsageStats>(initialTypesafeUsage);
  const [tsCost, setTsCost] = useState<number>(initialTypesafeCost);

  // Pure offline local topology derivation (zero network)
  useEffect(() => {
    let cancelled = false;
    desktopApi
      .prepareLlmRequest({
        task: "jev_cascade",
        sessionIndex,
        scopesOverride: ["metrics"],
      })
      .then((res) => {
        if (cancelled) return;
        const parsed = parseOfflineTopologyPayload(res.user_payload);
        setOfflineSummary(parsed);
      })
      .catch(() => {
        if (!cancelled) setOfflineSummary(null);
      });
    return () => {
      cancelled = true;
    };
  }, [sessionIndex]);

  const activeMarkdown = latestResult?.markdown ?? "";
  const activeDynamics = latestResult?.structured ?? null;

  const tsReq = Number(tsUsage?.requests ?? 0);
  const tsIn = Number(tsUsage?.input_tokens ?? 0);
  const tsOut = Number(tsUsage?.output_tokens ?? 0);

  return (
    <div className="report-page convergence-page">
      <div className="page-controls">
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
            <h3 className="card-title">语义与收敛分析</h3>
            <div style={{ fontSize: 12, color: "var(--fg-secondary)", marginTop: 3 }}>
              外发前会展示待发送的内容，确认后才会发送。分析结果不影响实测指标。
            </div>
          </div>

          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 8,
              flexWrap: "wrap",
            }}
          >
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => setPendingTask("convergence")}
            >
              收敛诊断
            </button>
            <button
              type="button"
              className="btn"
              onClick={() => setPendingTask("dynamics")}
            >
              收敛轨迹分析
            </button>
            <button
              type="button"
              className="btn btn-orch"
              onClick={() => setPendingTask("jev_cascade")}
              style={{ display: "inline-flex", alignItems: "center", gap: 5 }}
            >
              <Sparkles size={13} />
              <span>Jev 双阶段复核</span>
            </button>
          </div>
        </div>

        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            fontSize: 12,
            color: "var(--fg-muted)",
            flexWrap: "wrap",
            gap: 8,
          }}
        >
          <div
            className="tcer-num"
            style={{ display: "flex", gap: 10, flexWrap: "wrap" }}
          >
            <span>Jev 累计：{tsReq.toLocaleString()} 次请求</span>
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
            className="btn btn-xs btn-ghost"
            onClick={async () => {
              await desktopApi.clearTypesafeCache();
              setCacheNotice("已清空本地 TypeSafe 缓存");
              notifyToast("已清空本地 TypeSafe 缓存", "info");
            }}
          >
            清空本地 Jev 缓存
          </button>
        </div>
        {cacheNotice && (
          <div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
            {cacheNotice}
          </div>
        )}
      </div>

      {/* Offline Deterministic Session Convergence Summary Strip (Zero Network) */}
      {offlineSummary && (
        <div className="report-section">
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              flexWrap: "wrap",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <Activity size={14} style={{ color: "var(--accent-orch-bright)" }} />
              <span style={{ fontWeight: 650, fontSize: 13 }}>
                本地收敛分析
              </span>
              <Badge tone={offlineSummary.verdictTone}>
                {offlineSummary.verdictLabel}
              </Badge>
            </div>
            <span style={{ fontSize: 11.5, color: "var(--fg-muted)" }}>
              {sessionIndex === null
                ? "项目汇总"
                : `会话 #${sessionIndex + 1}`}
            </span>
          </div>

          <div className="convergence-stats">
            <div>
              <div>
                交互轮次与提问
              </div>
              <div
                className="tcer-num"
                style={{ fontWeight: 650, fontSize: 13, marginTop: 2 }}
              >
                {offlineSummary.totalTurns} 回合 /{" "}
                {offlineSummary.totalUserMessages} 条指令
              </div>
            </div>

            <div>
              <div>
                交付与验证
              </div>
              <div
                className="tcer-num"
                style={{
                  fontWeight: 650,
                  fontSize: 13,
                  marginTop: 2,
                  display: "flex",
                  alignItems: "center",
                  gap: 6,
                }}
              >
                <CheckCircle2
                  size={13}
                  style={{
                    color: offlineSummary.exitClean ? "#22c55e" : "#f59e0b",
                  }}
                />
                <span>
                  {offlineSummary.verificationPerformed
                    ? "已执行验证"
                    : "未检出末尾测试"}{" "}
                  ({offlineSummary.finalNetLoc >= 0 ? "+" : ""}
                  {offlineSummary.finalNetLoc.toLocaleString()} 行)
                </span>
              </div>
            </div>

            <div>
              <div>
                返工与报错
              </div>
              <div
                className="tcer-num"
                style={{ fontWeight: 650, fontSize: 13, marginTop: 2 }}
              >
                返工 {(offlineSummary.churnRate * 100).toFixed(1)}% / 报错{" "}
                {offlineSummary.toolErrors} 次
              </div>
            </div>

            <div>
              <div>
                关键转折
              </div>
              <div
                className="tcer-num"
                style={{ fontWeight: 650, fontSize: 13, marginTop: 2 }}
              >
                检出 {offlineSummary.singularities.length} 处关键节点
              </div>
            </div>
          </div>

          {offlineSummary.singularities.length > 0 && (
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 6,
                flexWrap: "wrap",
                fontSize: 11.5,
              }}
            >
              <span
                style={{
                  color: "var(--fg-muted)",
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 4,
                }}
              >
                <GitCommit size={12} />
                关键转折回合：
              </span>
              {offlineSummary.singularities.slice(0, 10).map((s, idx) => (
                <span
                  key={`${s.turn}-${idx}`}
                  className="convergence-turn"
                  title={`回合 T${s.turn}：工具调用 ${s.toolCalls} 次，报错 ${s.toolErrors} 次，代码 +${s.locAdded}/-${s.locDeleted}`}
                >
                  <span className="tcer-num">T{s.turn}</span>{" "}
                  <span>{singularityKindLabel(s.kind)}</span>
                </span>
              ))}
            </div>
          )}
        </div>
      )}

      {/* Waddington Phase Portrait + Report Reader */}
      {activeDynamics && (
        <WaddingtonPhasePortrait dynamics={activeDynamics} />
      )}

      {activeMarkdown ? (
        <div className="card">
          <div className="card-header">
            <h3 className="card-title">分析报告</h3>
            <CopyButton text={activeMarkdown} label="复制报告全文" />
          </div>
          {latestResult && latestResult.audit_warnings.length > 0 && (
            <div
              style={{
                marginBottom: 10,
                padding: "8px 12px",
                borderRadius: 6,
                background: "rgba(245, 158, 11, 0.12)",
                color: "#fde68a",
                fontSize: 12,
                display: "flex",
                alignItems: "center",
                gap: 7,
              }}
            >
              <AlertTriangle size={14} style={{ flexShrink: 0 }} />
              <span>
                质量自检提示：{latestResult.audit_warnings.join("；")}
              </span>
            </div>
          )}
          <MarkdownBlock text={activeMarkdown} />
        </div>
      ) : !offlineSummary ? (
        <EmptyState title="暂无可用的收敛分析" description="选择上方的分析方式，确认待发送的内容后开始分析。" />
      ) : null}

      {/* Outbound Confirmation Gate Modal */}
      <OutboundConfirmModal
        open={pendingTask !== null}
        task={pendingTask ?? ""}
        sessionIndex={sessionIndex}
        configVersion={configVersion}
        onClose={() => setPendingTask(null)}
        onCompleted={(res) => {
          setLatestResult(res);
          setTsUsage(res.typesafe_usage);
          setTsCost(res.typesafe_cost_usd);
        }}
      />
    </div>
  );
}

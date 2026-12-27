import React, { useEffect, useMemo, useRef, useState } from "react";
import { Info, MessageSquareWarning, Search, Trash2 } from "lucide-react";
import {
  Badge,
  CodeBlock,
  CopyButton,
  Drawer,
  EmptyState,
  KpiCard,
  Modal,
  MultiSeriesLineChart,
  notifyToast,
  roleShortLabel,
} from "@tcer/ui";
import { localizeServerError, serverApi } from "../api";

function errText(err: unknown): string {
  return localizeServerError(
    err instanceof Error ? err.message : String(err),
  );
}

function mdaLabel(layer: unknown): string {
  switch (String(layer || "")) {
    case "mechanics":
      return "机制层";
    case "dynamics":
      return "动态层";
    case "aesthetics":
      return "体验层";
    case "cross":
      return "跨层";
    default:
      return String(layer || "未分层");
  }
}

function statusText(st: unknown): string {
  switch (String(st || "")) {
    case "active":
      return "生效";
    case "draft":
      return "草稿";
    case "deprecated":
      return "已废弃";
    case "open":
      return "待处理";
    case "approved":
      return "已批准";
    case "accepted":
      return "已采纳";
    case "rejected":
      return "已退回";
    case "superseded":
      return "已替代";
    case "nominated":
      return "已提名";
    default:
      return String(st || "-");
  }
}

function actionLabel(act: unknown): string {
  switch (String(act || "")) {
    case "create":
    case "add":
      return "新增词条";
    case "update":
      return "修订词条";
    case "deprecate":
      return "废弃词条";
    default:
      return "新增 / 修订";
  }
}

function contextStatusBadge(st: unknown): {
  label: string;
  tone: "success" | "warn" | "neutral";
  tip: string;
} {
  switch (String(st || "")) {
    case "covered":
      return {
        label: "已覆盖",
        tone: "success",
        tip: "已在项目上下文文件读取记录或人工干预登记中命中该术语",
      };
    case "uncovered":
      return {
        label: "实证缺失",
        tone: "warn",
        tip: "已观测到项目 AGENTS.md / CLAUDE.md 全文读取，但其中尚未收录该术语",
      };
    default:
      return {
        label: "未观测",
        tone: "neutral",
        tip: "尚未观测到该项目上下文文件全文读取或干预登记（建议核查并导出）",
      };
  }
}

function auditViewText(v: unknown): string {
  switch (String(v || "")) {
    case "personal":
    case "personal_grantee":
      return "同伴受托查看";
    case "diagnosis":
      return "管理聚合诊断";
    case "personal_self":
      return "本人查阅";
    default:
      return String(v || "-");
  }
}

function verdictMeta(v: unknown): {
  label: string;
  tone: "success" | "danger" | "neutral" | "warn";
} {
  switch (String(v || "")) {
    case "improved":
      return { label: "误读显著下降", tone: "success" };
    case "regressed":
      return { label: "误读回退上升", tone: "danger" };
    case "inconclusive":
    case "unchanged":
      return { label: "暂未测出差异", tone: "neutral" };
    default:
      return { label: "样本积累中", tone: "neutral" };
  }
}

function roleDisplay(r: string): string {
  switch (r) {
    case "reviewer":
      return "概念评审员";
    case "manager":
      return "团队管理者";
    case "admin":
      return "站点管理员";
    case "concept_owner":
      return "概念负责人";
    default:
      return r;
  }
}

function fmtEpochSec(v: unknown): string {
  const n = Number(v ?? 0);
  if (!n || !Number.isFinite(n) || n <= 0) return "-";
  const ms = n > 1e11 ? n : n * 1000;
  return new Date(ms).toLocaleString("zh-CN", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

/* ==========================================================================
   1. 我的概念 (Personal Concept Alignment & Privacy Controls — R1, R2, R4, R5)
   ========================================================================== */

export function ConceptsMeView({
  username,
  grantedBy,
  functionsMap,
}: {
  username: string;
  grantedBy: string[];
  functionsMap: Record<string, string>;
}) {
  const [asOwner, setAsOwner] = useState<string>(username);
  const [data, setData] = useState<Record<string, unknown> | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [fnVal, setFnVal] = useState("");
  const [teamVal, setTeamVal] = useState("");
  const [granteeInput, setGranteeInput] = useState("");
  const [msg, setMsg] = useState<string | null>(null);
  const [expandedSlug, setExpandedSlug] = useState<string | null>(null);
  const reqSeqRef = useRef(0);

  // Raise dispute modal
  const [disputeSlug, setDisputeSlug] = useState<string | null>(null);
  const [disputeBody, setDisputeBody] = useState("");

  const load = (targetOwner = asOwner) => {
    const reqId = ++reqSeqRef.current;
    setLoadError(null);
    serverApi
      .conceptsMe(targetOwner === username ? undefined : targetOwner)
      .then((res) => {
        if (reqId !== reqSeqRef.current) return;
        setData(res);
        const prof = (res.profile as Record<string, unknown>) || {};
        setFnVal(String(prof.function ?? ""));
        setTeamVal(String(prof.team ?? ""));
      })
      .catch((err) => {
        if (reqId !== reqSeqRef.current) return;
        const text = errText(err);
        setLoadError(text);
        setMsg(text);
      });
  };

  useEffect(() => {
    load(asOwner);
  }, [asOwner]);

  if (loadError && !data) {
    return (
      <div className="srv-stack">
        <EmptyState
          title="个人概念对齐档案加载失败"
          description={loadError}
          action={
            <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
              {asOwner !== username && (
                <button
                  type="button"
                  className="btn btn-sm btn-primary"
                  onClick={() => {
                    setData(null);
                    setAsOwner(username);
                  }}
                >
                  返回本人视角 ({username})
                </button>
              )}
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => load(asOwner)}
              >
                重新加载
              </button>
            </div>
          }
        />
      </div>
    );
  }

  if (!data) return <div className="card">正在加载个人概念对齐档案…</div>;

  const isGranteeView = Boolean(data.viewing_as_grantee);
  const prof = (data.profile as Record<string, unknown>) || {};
  const consentObj = (data.consent as Record<string, unknown>) || {};
  const consentedSessions = Number(consentObj.consented_sessions ?? 0);
  const totalSessions = Number(consentObj.total_sessions ?? 0);
  const consentOn = Boolean(consentedSessions > 0 || data.consented);
  const fnSource = String(prof.function_source ?? "");

  const misreads = (data.ai_misreads as Record<string, unknown>[]) || [];
  const totalMisreadEvents = misreads.reduce(
    (acc, m) => acc + Number(m.events ?? 1),
    0,
  );
  const terms = (data.terms as Record<string, unknown>[]) || [];
  const substitutions =
    (data.substitutions as Record<string, unknown>[]) || [];
  const myDisputes = (data.disputes as Record<string, unknown>[]) || [];
  const jargon = (data.private_jargon as Record<string, unknown>[]) || [];
  const fidelity = (data.fidelity as Record<string, unknown>) || {};
  const grants = (data.grants as string[]) || [];
  const accessLog = (data.access_log as Record<string, unknown>[]) || [];

  return (
    <div className="srv-stack">
      {/* R2 Privacy Notice & Grantee Switcher */}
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
            gap: 8,
            flexWrap: "wrap",
          }}
        >
          <Badge tone="success">R2 个人隐私隔离</Badge>
          <strong>个人概念档案仅您本人（或您显式授权的同伴）可见</strong>
          {fnSource === "inferred" && (
            <Badge
              tone="warn"
              title="红线 R5：当前职能由语料推断得出，仅用于聚合探索，不参与个人对比定论；建议在下方手动确认您的职能"
            >
              R5 推断职能不作个人结论
            </Badge>
          )}
        </div>

        {grantedBy.length > 0 && (
          <select
            className="select"
            value={asOwner}
            onChange={(e) => setAsOwner(e.target.value)}
          >
            <option value={username}>查看我自己 ({username})</option>
            {grantedBy.map((g) => (
              <option key={g} value={g}>
                查看受托同伴：{g}
              </option>
            ))}
          </select>
        )}
      </div>

      {msg && (
        <div className="srv-rail-card srv-rail-orch" style={{ fontSize: 12.5 }}>
          {msg}
        </div>
      )}

      {/* R1 Consent & Profile Editor */}
      {!isGranteeView && (
        <div className="card">
          <div className="card-header">
            <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
              <h3 className="card-title">职能档案与语义分析授权</h3>
              <Badge tone={consentOn ? "success" : "neutral"}>
                {consentOn
                  ? `已授权 ${consentedSessions}${totalSessions ? ` / ${totalSessions}` : ""} 条会话`
                  : "未开启团队概念授权"}
              </Badge>
            </div>
            <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
              <button
                type="button"
                className="btn btn-sm btn-primary"
                onClick={async () => {
                  try {
                    const res = await serverApi.conceptsPost("/consent", {
                      on: true,
                    });
                    setMsg(
                      `已开启团队概念语义分析授权（更新 ${String(res.updated ?? 0)} 条会话）`,
                    );
                    load();
                  } catch (err) {
                    setMsg(errText(err));
                  }
                }}
              >
                开启语义授权
              </button>
              <button
                type="button"
                className="btn btn-sm btn-danger"
                onClick={async () => {
                  try {
                    await serverApi.conceptsPost("/consent", { on: false });
                    setMsg("已撤回语义授权并级联擦除全部衍生语段与误读记录");
                    load();
                  } catch (err) {
                    setMsg(errText(err));
                  }
                }}
              >
                撤回授权并级联擦除
              </button>
            </div>
          </div>

          <div
            style={{
              display: "flex",
              gap: 10,
              alignItems: "flex-end",
              flexWrap: "wrap",
            }}
          >
            <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                我的职能角色
              </span>
              <select
                className="select"
                value={fnVal}
                onChange={(e) => setFnVal(e.target.value)}
              >
                <option value="">未设置</option>
                {Object.entries(functionsMap).map(([k, lbl]) => (
                  <option key={k} value={k}>
                    {lbl}
                  </option>
                ))}
              </select>
            </label>
            <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                所属小组 / 团队
              </span>
              <input
                className="input"
                placeholder="例如 客户端组"
                value={teamVal}
                onChange={(e) => setTeamVal(e.target.value)}
              />
            </label>
            <button
              type="button"
              className="btn"
              onClick={async () => {
                try {
                  await serverApi.conceptsPost("/my-profile", {
                    function: fnVal,
                    team: teamVal,
                  });
                  setMsg("个人职能档案已保存");
                  load();
                } catch (err) {
                  setMsg(errText(err));
                }
              }}
            >
              保存档案
            </button>
          </div>
        </div>
      )}

      {/* KPIs */}
      <div className="kpi-grid">
        <KpiCard
          label="使用的团队概念数"
          value={String(
            (data.richness as Record<string, unknown>)?.concepts_used ??
              data.concepts_used ??
              0,
          )}
          sub="概念丰富度高是领域表达清晰的优势"
        />
        <KpiCard
          label="AI 概念误读总次数"
          value={String(totalMisreadEvents)}
          sub={`涉及 ${misreads.length} 个团队概念`}
        />
        <KpiCard
          label="子代理派发概念保真度"
          value={
            fidelity.ratio !== null && fidelity.ratio !== undefined
              ? `${(Number(fidelity.ratio) * 100).toFixed(1)}%`
              : "-"
          }
          sub={`派发 ${String(fidelity.dispatches ?? 0)} 次（保留 ${String(fidelity.kept ?? 0)}/${String(fidelity.expected ?? 0)}）`}
        />
        <KpiCard
          label="个人高频未收录词"
          value={String(jargon.length)}
          sub="仅本人高频使用的候选领域表达"
        />
      </div>

      {/* AI Misreads (Grouped by Concept + Expandable Evidence) & Private Jargon */}
      <div className="srv-grid-2">
        <div className="data-table-wrap">
          <div className="srv-table-headbar">
            <span className="srv-table-title tcer-num">
              AI 最常误解我的词 ({misreads.length})
            </span>
            <span style={{ fontSize: 11, color: "var(--fg-muted)" }}>
              点击词条展开原文纠正对照
            </span>
          </div>
          {misreads.length === 0 ? (
            <div
              style={{
                padding: 18,
                fontSize: 12.5,
                color: "var(--fg-secondary)",
              }}
            >
              暂未检出提问携带团队术语后的纠偏返工事件。
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>概念</th>
                  <th className="num">误读率 (事件/用法)</th>
                  <th className="num">团队误读率</th>
                  <th className="num">估算损耗</th>
                  <th>操作</th>
                </tr>
              </thead>
              <tbody>
                {misreads.slice(0, 25).map((m, i) => {
                  const s = String(m.slug ?? "");
                  const evs = Number(m.events ?? 1);
                  const uses = Number(m.uses ?? evs);
                  const exactCnt = Number(m.exact_events ?? 0);
                  const examples = Array.isArray(m.examples)
                    ? (m.examples as Record<string, unknown>[])
                    : [];
                  const isExp = expandedSlug === s;
                  return (
                    <React.Fragment key={`${s}-${i}`}>
                      <tr>
                        <td>
                          <button
                            type="button"
                            className="srv-entity-btn"
                            onClick={() =>
                              setExpandedSlug(isExp ? null : s)
                            }
                          >
                            {String(m.label ?? s)}
                          </button>
                        </td>
                        <td className="num">
                          {m.rate !== null && m.rate !== undefined
                            ? `${(Number(m.rate) * 100).toFixed(1)}%`
                            : "-"}{" "}
                          <span style={{ color: "var(--fg-muted)", fontSize: 11 }}>
                            ({evs}/{uses})
                          </span>
                        </td>
                        <td className="num">
                          {m.team_rate !== null && m.team_rate !== undefined
                            ? `${(Number(m.team_rate) * 100).toFixed(1)}%`
                            : "-"}
                        </td>
                        <td className="num">
                          <span className="metric-val-cost">
                            {m.cost_usd_est !== null &&
                            m.cost_usd_est !== undefined
                              ? `$${Number(m.cost_usd_est).toFixed(3)}`
                              : "不适用"}
                          </span>
                          {evs > 0 && exactCnt > 0 && (
                            <div
                              style={{
                                fontSize: 10.5,
                                color: "var(--fg-muted)",
                              }}
                            >
                              精确回合 {exactCnt}/{evs}
                            </div>
                          )}
                        </td>
                        <td>
                          <div style={{ display: "flex", gap: 6 }}>
                            {examples.length > 0 && (
                              <button
                                type="button"
                                className="btn btn-xs"
                                onClick={() =>
                                  setExpandedSlug(isExp ? null : s)
                                }
                              >
                                {isExp ? "收起证据" : `证据 (${examples.length})`}
                              </button>
                            )}
                            {!isGranteeView && Boolean(m.in_termbase) && (
                              <button
                                type="button"
                                className="btn btn-xs"
                                title="认为团队基线定义有歧义？提交质疑"
                                onClick={() => {
                                  setDisputeSlug(s);
                                  setDisputeBody("");
                                }}
                              >
                                质疑基线
                              </button>
                            )}
                          </div>
                        </td>
                      </tr>
                      {isExp && examples.length > 0 && (
                        <tr>
                          <td
                            colSpan={5}
                            style={{ background: "var(--bg-1)", padding: "10px 14px" }}
                          >
                            <div
                              style={{
                                display: "flex",
                                flexDirection: "column",
                                gap: 8,
                              }}
                            >
                              {examples.map((ex, ei) => (
                                <div
                                  key={ei}
                                  className="srv-rail-card srv-rail-warn"
                                  style={{ fontSize: 12 }}
                                >
                                  <div>
                                    <span style={{ color: "#93c5fd" }}>
                                      原始提问：
                                    </span>
                                    {String(ex.usage ?? "")}
                                  </div>
                                  <div>
                                    <span style={{ color: "#fcd34d" }}>
                                      后续纠偏：
                                    </span>
                                    {String(ex.correction ?? "")}
                                  </div>
                                </div>
                              ))}
                            </div>
                          </td>
                        </tr>
                      )}
                    </React.Fragment>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>

        <div className="data-table-wrap">
          <div className="srv-table-headbar">
            <span className="srv-table-title tcer-num">
              个人高频未收录词 ({jargon.length})
            </span>
          </div>
          {jargon.length === 0 ? (
            <div
              style={{
                padding: 18,
                fontSize: 12.5,
                color: "var(--fg-secondary)",
              }}
            >
              暂无仅您本人使用的未收录高频新词候选。
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>词面</th>
                  <th className="num">出现频次</th>
                  <th>相近概念提示</th>
                  <th>操作</th>
                </tr>
              </thead>
              <tbody>
                {jargon.slice(0, 20).map((j, i) => {
                  const surf = String(j.surface ?? "");
                  return (
                    <tr key={i}>
                      <td style={{ fontWeight: 600 }}>{surf}</td>
                      <td className="num">{String(j.freq ?? j.count ?? 0)}</td>
                      <td style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                        {j.nearest_label
                          ? `接近「${String(j.nearest_label)}」`
                          : "-"}
                      </td>
                      <td>
                        {!isGranteeView && (
                          <div style={{ display: "flex", gap: 6 }}>
                            <button
                              type="button"
                              className="btn btn-xs btn-primary"
                              onClick={async () => {
                                try {
                                  await serverApi.conceptsPost("/candidate", {
                                    surface: surf,
                                    action: "nominate",
                                  });
                                  load();
                                } catch (err) {
                                  notifyToast(errText(err), "warn");
                                }
                              }}
                            >
                              提名为团队候选
                            </button>
                            <button
                              type="button"
                              className="btn btn-xs"
                              onClick={async () => {
                                try {
                                  await serverApi.conceptsPost("/candidate", {
                                    surface: surf,
                                    action: "ignore",
                                  });
                                  load();
                                } catch (err) {
                                  notifyToast(errText(err), "warn");
                                }
                              }}
                            >
                              无需收录
                            </button>
                          </div>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>
      </div>

      {/* Personal Concept Usage Profile & AI Substitutions */}
      {(terms.length > 0 || substitutions.length > 0 || myDisputes.length > 0) && (
        <div className="srv-grid-2">
          {terms.length > 0 && (
            <div className="data-table-wrap">
              <div className="srv-table-headbar">
                <span className="srv-table-title tcer-num">
                  我的团队概念使用谱系 ({terms.length})
                </span>
              </div>
              <table className="data-table">
                <thead>
                  <tr>
                    <th>概念</th>
                    <th className="num">提及次数</th>
                    <th className="num">涉及会话</th>
                    <th className="num">误读次数</th>
                    <th>基线反馈</th>
                  </tr>
                </thead>
                <tbody>
                  {terms.slice(0, 15).map((t) => {
                    const s = String(t.slug ?? "");
                    return (
                      <tr key={s}>
                        <td
                          style={{ fontWeight: 600 }}
                          title={String(t.definition ?? "")}
                        >
                          {String(t.label ?? s)}
                        </td>
                        <td className="num">{String(t.uses ?? 0)}</td>
                        <td className="num">{String(t.sessions ?? 0)}</td>
                        <td className="num">{String(t.misreads ?? 0)}</td>
                        <td>
                          {!isGranteeView && (
                            <button
                              type="button"
                              className="btn btn-xs"
                              onClick={() => {
                                setDisputeSlug(s);
                                setDisputeBody("");
                              }}
                            >
                              质疑基线
                            </button>
                          )}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}

          {(substitutions.length > 0 || myDisputes.length > 0) && (
            <div className="srv-stack">
              {substitutions.length > 0 && (
                <div className="data-table-wrap">
                  <div className="srv-table-headbar">
                    <span className="srv-table-title tcer-num">
                      AI 回复同义换词记录 ({substitutions.length})
                    </span>
                  </div>
                  <table className="data-table">
                    <thead>
                      <tr>
                        <th>我的表述</th>
                        <th>AI 改用术语</th>
                        <th className="num">次数</th>
                      </tr>
                    </thead>
                    <tbody>
                      {substitutions.slice(0, 10).map((sb, idx) => (
                        <tr key={idx}>
                          <td style={{ fontWeight: 600 }}>
                            {String(sb.from_label ?? sb.from_slug)}
                          </td>
                          <td>{String(sb.to_label ?? sb.to_slug)}</td>
                          <td className="num">{String(sb.n ?? 0)}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}

              {myDisputes.length > 0 && (
                <div className="data-table-wrap">
                  <div className="srv-table-headbar">
                    <span className="srv-table-title tcer-num">
                      我提交的基线质疑 ({myDisputes.length})
                    </span>
                  </div>
                  <table className="data-table">
                    <thead>
                      <tr>
                        <th>概念</th>
                        <th>我的质疑</th>
                        <th>状态与回复</th>
                      </tr>
                    </thead>
                    <tbody>
                      {myDisputes.map((d) => (
                        <tr key={String(d.id)}>
                          <td className="tcer-mono">{String(d.slug)}</td>
                          <td>{String(d.body)}</td>
                          <td>
                            <Badge
                              tone={
                                d.status === "accepted"
                                  ? "success"
                                  : d.status === "rejected"
                                    ? "danger"
                                    : "warn"
                              }
                            >
                              {statusText(d.status)}
                            </Badge>
                            {Boolean(d.reply) && (
                              <div
                                style={{
                                  fontSize: 11.5,
                                  color: "var(--fg-secondary)",
                                  marginTop: 3,
                                }}
                              >
                                {String(d.reply)}
                              </div>
                            )}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </div>
          )}
        </div>
      )}

      {/* Personal View Grant & R4 Access Audit Log */}
      {!isGranteeView && (
        <div className="srv-grid-2">
          <div className="card">
            <div className="card-header">
              <h3 className="card-title">个人视图同伴授权管理</h3>
            </div>
            <div style={{ display: "flex", gap: 8, marginBottom: 10 }}>
              <input
                className="input"
                style={{ flex: 1 }}
                placeholder="输入受托同伴（如导师）账号名…"
                value={granteeInput}
                onChange={(e) => setGranteeInput(e.target.value)}
              />
              <button
                type="button"
                className="btn btn-primary"
                disabled={!granteeInput.trim()}
                onClick={async () => {
                  try {
                    await serverApi.conceptsPost("/grant", {
                      grantee: granteeInput.trim(),
                    });
                    setGranteeInput("");
                    load();
                  } catch (err) {
                    setMsg(errText(err));
                  }
                }}
              >
                授予查看权
              </button>
            </div>
            <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
              {grants.length === 0 ? (
                <span style={{ fontSize: 12, color: "var(--fg-muted)" }}>
                  当前未授权任何同伴查看您的个人概念视图
                </span>
              ) : (
                grants.map((g) => (
                  <span key={g} className="badge badge-native">
                    {g}
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{
                        border: "none",
                        color: "#fca5a5",
                        cursor: "pointer",
                        marginLeft: 4,
                        padding: 0,
                      }}
                      title="立即撤销查看授权"
                      onClick={async () => {
                        await serverApi.conceptsPost("/grant", {
                          grantee: g,
                          revoke: true,
                        });
                        load();
                      }}
                    >
                      ×
                    </button>
                  </span>
                ))
              )}
            </div>
          </div>

          <div className="data-table-wrap">
            <div className="srv-table-headbar">
              <span className="srv-table-title tcer-num">
                R4 访问审计透明日志 ({accessLog.length})
              </span>
            </div>
            {accessLog.length === 0 ? (
              <div
                style={{
                  padding: 16,
                  fontSize: 12,
                  color: "var(--fg-secondary)",
                }}
              >
                暂无他人受托访问您个人概念档案的记录。
              </div>
            ) : (
              <table className="data-table">
                <thead>
                  <tr>
                    <th>访问时间</th>
                    <th>访问者账号</th>
                    <th>访问类型</th>
                  </tr>
                </thead>
                <tbody>
                  {accessLog.map((l, idx) => (
                    <tr key={idx}>
                      <td className="tcer-num" style={{ fontSize: 11.5 }}>
                        {fmtEpochSec(l.at ?? l.ts)}
                      </td>
                      <td className="tcer-mono">{String(l.viewer ?? "-")}</td>
                      <td>{auditViewText(l.view)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </div>
        </div>
      )}

      <Modal
        open={disputeSlug !== null}
        title={`反馈基线定义问题：${disputeSlug ?? ""}`}
        onClose={() => setDisputeSlug(null)}
        footer={
          <>
            <button
              type="button"
              className="btn"
              onClick={() => setDisputeSlug(null)}
            >
              取消
            </button>
            <button
              type="button"
              className="btn btn-primary"
              disabled={!disputeBody.trim()}
              onClick={async () => {
                if (!disputeSlug) return;
                try {
                  await serverApi.conceptsPost("/dispute", {
                    slug: disputeSlug,
                    body: disputeBody.trim(),
                  });
                  setDisputeSlug(null);
                  setMsg("已提交基线质疑，概念负责人或评审员必须予以回复处理");
                  load();
                } catch (err) {
                  setMsg(errText(err));
                }
              }}
            >
              提交质疑
            </button>
          </>
        }
      >
        <textarea
          className="textarea"
          style={{ width: "100%" }}
          placeholder="请说明当前团队基线定义哪里存在边界歧义、遗漏了某职能用法或与实际代码不符…"
          value={disputeBody}
          onChange={(e) => setDisputeBody(e.target.value)}
        />
      </Modal>
    </div>
  );
}

/* ==========================================================================
   2. 团队概念 (Organization Concept Directory, Trend, Co-occurrence & Context Pack)
   ========================================================================== */

export function ConceptsOrgView({
  canReview,
}: {
  canReview: boolean;
  currentUsername?: string;
}) {
  const [data, setData] = useState<Record<string, unknown> | null>(null);
  const [detail, setDetail] = useState<Record<string, unknown> | null>(null);
  const [ctxProject, setCtxProject] = useState("");
  const [ctxMode, setCtxMode] = useState("compact");
  const [ctxPack, setCtxPack] = useState<string | null>(null);
  const [ctxSlugs, setCtxSlugs] = useState<string[]>([]);
  const [msg, setMsg] = useState<string | null>(null);
  const [errMsg, setErrMsg] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const reqSeqRef = useRef(0);

  const [searchQ, setSearchQ] = useState("");
  const [layerFilter, setLayerFilter] = useState("all");
  const [trendSlug, setTrendSlug] = useState<string>("");

  // Inline dispute submission inside Concept Detail Drawer
  const [drawerDispute, setDrawerDispute] = useState("");
  const [drawerMsg, setDrawerMsg] = useState<string | null>(null);

  const load = () => {
    const reqId = ++reqSeqRef.current;
    setLoadError(null);
    serverApi
      .conceptsOrg()
      .then((res) => {
        if (reqSeqRef.current !== reqId) return;
        setData(res);
        const tr = (res.trend as Record<string, unknown>) || {};
        const ser = (tr.series as Record<string, unknown>[]) || [];
        if (ser.length > 0 && !trendSlug) {
          setTrendSlug(String(ser[0].slug ?? ""));
        }
      })
      .catch((err) => {
        if (reqSeqRef.current !== reqId) return;
        setLoadError(errText(err));
      });
  };

  useEffect(() => {
    load();
  }, []);

  const concepts = (data?.concepts as Record<string, unknown>[]) || [];

  const slugToLabel = useMemo(() => {
    const map = new Map<string, string>();
    for (const c of concepts) {
      const s = String(c.slug ?? "");
      const lbl = String(c.pref_label ?? c.label ?? s);
      if (s) map.set(s, lbl);
    }
    return map;
  }, [concepts]);

  const filteredConcepts = useMemo(() => {
    const q = searchQ.trim().toLowerCase();
    return concepts.filter((c) => {
      if (
        layerFilter !== "all" &&
        String(c.mda_layer || "") !== layerFilter
      ) {
        return false;
      }
      if (q) {
        const alts = Array.isArray(c.alt_labels)
          ? (c.alt_labels as string[]).join(" ")
          : "";
        const hay = `${String(c.slug ?? "")} ${String(c.label ?? "")} ${String(c.term_en ?? "")} ${String(c.definition ?? "")} ${alts}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }, [concepts, searchQ, layerFilter]);

  if (!data && loadError) {
    return (
      <EmptyState
        title="团队概念图谱加载失败"
        description={loadError}
        action={
          <button
            type="button"
            className="btn btn-sm btn-primary"
            onClick={load}
          >
            重新加载
          </button>
        }
      />
    );
  }
  if (!data) return <div className="card">正在加载团队概念图谱…</div>;

  const projects = (data.projects as string[]) || [];
  const health = (data.health as Record<string, unknown>) || {};
  const trendObj = (data.trend as Record<string, unknown>) || {};
  const trendMonths = (trendObj.months as string[]) || [];
  const trendSeries = (trendObj.series as Record<string, unknown>[]) || [];
  const activeTrendSerie =
    trendSeries.find((s) => String(s.slug) === trendSlug) ?? trendSeries[0];

  const cooccRaw = data.cooccurrence as
    | Record<string, unknown>[]
    | { edges?: Record<string, unknown>[] }
    | null;
  const coocc: Record<string, unknown>[] = Array.isArray(cooccRaw)
    ? cooccRaw
    : cooccRaw?.edges || [];
  const candidates = (data.candidates as Record<string, unknown>[]) || [];

  // Correctly unwrap `detail.concept` AND `detail.concept.entry`
  const detailConceptRow =
    (detail?.concept as Record<string, unknown> | undefined) ?? detail;
  const detailEntry =
    (detailConceptRow?.entry as Record<string, unknown> | undefined) ??
    detailConceptRow;
  const detailSlug = String(
    detailConceptRow?.slug ?? detailEntry?.slug ?? "",
  );
  const detailStats = (detail?.stats as Record<string, unknown>) || {};
  const detailFunctions =
    (detail?.functions as Record<string, unknown>[]) || [];
  const detailEvidence =
    (detail?.evidence as Record<string, unknown>[]) || [];
  const detailHistory =
    (detail?.history as Record<string, unknown>[]) || [];
  const detailDisputes =
    (detail?.disputes as Record<string, unknown>[]) || [];

  return (
    <div className="srv-stack">
      {/* Context Pack Generator + T0 Intervention Recorder */}
      <div className="card">
        <div className="card-header">
          <h3 className="card-title">
            项目规则文件（AGENTS.md / CLAUDE.md）术语段导出与干预锚点登记
          </h3>
          <span
            className="srv-info-hint"
            title="按项目自动筛出历史出现过或曾被 AI 误读的术语，避免往根级规则堆砌无关说明；登记 T0 时间锚点后可在「概念诊断」检验前后误读率变化"
          >
            <Info size={11} />
            按项目按需裁剪 + T0 实证闭环
          </span>
        </div>

        <div
          style={{
            display: "flex",
            gap: 8,
            flexWrap: "wrap",
            alignItems: "center",
          }}
        >
          <select
            className="select"
            value={ctxProject}
            onChange={(e) => setCtxProject(e.target.value)}
          >
            <option value="">全部项目通用术语段</option>
            {projects.map((p) => (
              <option key={p} value={p}>
                项目：{p}
              </option>
            ))}
          </select>

          <select
            className="select"
            value={ctxMode}
            onChange={(e) => setCtxMode(e.target.value)}
          >
            <option value="compact">
              精简版（定义 + 常见误解反例，推荐写入仓库规则）
            </option>
            <option value="full">
              完整版（额外展开各职能协作表述）
            </option>
          </select>

          <button
            type="button"
            className="btn btn-primary"
            onClick={async () => {
              setMsg(null);
              setErrMsg(null);
              try {
                const res = await serverApi.conceptsContext(
                  ctxProject,
                  ctxMode,
                );
                setCtxPack(String(res.markdown ?? ""));
                const slugsArr =
                  ((res.included_slugs ?? res.slugs) as string[]) || [];
                setCtxSlugs(slugsArr);
              } catch (err) {
                setErrMsg(errText(err));
              }
            }}
          >
            生成项目术语段
          </button>

          {ctxPack && ctxProject && ctxSlugs.length > 0 && (
            <button
              type="button"
              className="btn btn-orch tcer-num"
              onClick={async () => {
                setMsg(null);
                setErrMsg(null);
                try {
                  await serverApi.conceptsPost("/context/intervene", {
                    project: ctxProject,
                    slugs: ctxSlugs,
                    mode: ctxMode,
                    note: "写入项目 CLAUDE.md / AGENTS.md",
                  });
                  setMsg(
                    `已登记项目「${ctxProject}」上下文干预锚点 T0（覆盖 ${ctxSlugs.length} 个术语），后续可在「概念诊断」观测前后误读率对照`,
                  );
                } catch (err) {
                  setErrMsg(errText(err));
                }
              }}
            >
              登记已合入项目规则 (T0 锚点，{ctxSlugs.length} 词)
            </button>
          )}
        </div>

        {msg && (
          <div style={{ marginTop: 8, fontSize: 12, color: "#86efac" }}>
            {msg}
          </div>
        )}
        {errMsg && (
          <div style={{ marginTop: 8, fontSize: 12, color: "#fca5a5" }}>
            {errMsg}
          </div>
        )}

        {ctxPack && (
          <div style={{ marginTop: 10 }}>
            <CodeBlock
              title={`可粘贴进 ${ctxProject || "项目"} AGENTS.md / CLAUDE.md 的权威术语段`}
              code={ctxPack}
              maxHeight={220}
            />
          </div>
        )}
      </div>

      {/* Governance Health Summary Strip */}
      {Object.keys(health).length > 0 && (
        <div className="kpi-grid">
          <KpiCard
            label="已生效基线概念"
            value={String(health.n_active ?? concepts.length)}
            sub={`总词条 ${String(health.n_concepts ?? concepts.length)}（草稿 ${String(health.n_draft ?? 0)}）`}
          />
          <KpiCard
            label="待评审变更提案"
            value={String(health.open_proposals ?? 0)}
          />
          <KpiCard
            label="待回复基线质疑"
            value={String(health.open_disputes ?? 0)}
            sub={
              health.oldest_dispute_days !== null &&
              health.oldest_dispute_days !== undefined
                ? `最久积压 ${String(health.oldest_dispute_days)} 天`
                : undefined
            }
          />
          <KpiCard
            label="待指派负责人概念"
            value={String(
              Array.isArray(health.no_owner) ? health.no_owner.length : 0,
            )}
          />
        </div>
      )}

      {/* Active Team Concepts Directory */}
      <div className="data-table-wrap">
        <div className="srv-table-headbar">
          <span className="srv-table-title tcer-num">
            团队权威概念目录 ({filteredConcepts.length} / {concepts.length})
          </span>

          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 8,
              flexWrap: "wrap",
            }}
          >
            <div
              style={{
                position: "relative",
                display: "inline-flex",
                alignItems: "center",
              }}
            >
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
                style={{ paddingLeft: 28, width: 200, height: 28 }}
                placeholder="搜索概念名、别名、定义…"
                value={searchQ}
                onChange={(e) => setSearchQ(e.target.value)}
              />
            </div>

            <div className="pill-strip">
              {[
                { id: "all", label: "全部层级" },
                { id: "mechanics", label: "机制层" },
                { id: "dynamics", label: "动态层" },
                { id: "aesthetics", label: "体验层" },
                { id: "cross", label: "跨层" },
              ].map((l) => (
                <button
                  key={l.id}
                  type="button"
                  className={`pill-btn ${layerFilter === l.id ? "active" : ""}`}
                  onClick={() => setLayerFilter(l.id)}
                >
                  {l.label}
                </button>
              ))}
            </div>
          </div>
        </div>

        {filteredConcepts.length === 0 ? (
          <div style={{ padding: 24 }}>
            <EmptyState title="暂无匹配的团队概念词条" />
          </div>
        ) : (
          <table className="data-table">
            <thead>
              <tr>
                <th>标准术语</th>
                <th>架构层级</th>
                <th>状态</th>
                <th>权威定义</th>
                <th className="num">提及次数</th>
                <th className="num">覆盖人数/项目</th>
                <th className="num">误读率 (≥3人披露)</th>
                <th>操作</th>
              </tr>
            </thead>
            <tbody>
              {filteredConcepts.map((c) => {
                const slug = String(c.slug ?? "");
                const label = String(c.pref_label ?? c.label ?? slug);
                return (
                  <tr key={slug}>
                    <td>
                      <div style={{ fontWeight: 600 }}>{label}</div>
                      <div
                        className="tcer-mono"
                        style={{ fontSize: 10.5, color: "var(--fg-muted)" }}
                      >
                        {slug}
                        {c.version ? ` v${String(c.version)}` : ""}
                      </div>
                    </td>
                    <td>
                      <Badge tone="neutral">{mdaLabel(c.mda_layer)}</Badge>
                    </td>
                    <td>
                      <Badge
                        tone={c.status === "active" ? "success" : "warn"}
                      >
                        {statusText(c.status ?? "active")}
                      </Badge>
                    </td>
                    <td style={{ maxWidth: 340 }}>
                      {String(c.definition ?? "")}
                    </td>
                    <td className="num">{String(c.uses ?? 0)}</td>
                    <td className="num">
                      {String(c.persons ?? 0)} 人 / {String(c.projects ?? 0)} 项
                    </td>
                    <td className="num">
                      {c.misread_rate !== null &&
                      c.misread_rate !== undefined ? (
                        `${(Number(c.misread_rate) * 100).toFixed(1)}%`
                      ) : (
                        <span
                          style={{ fontSize: 11, color: "var(--fg-muted)" }}
                        >
                          隐私隐藏 (&lt;3人)
                        </span>
                      )}
                    </td>
                    <td>
                      <button
                        type="button"
                        className="btn btn-xs"
                        onClick={async () => {
                          try {
                            setDrawerMsg(null);
                            setDrawerDispute("");
                            const d = await serverApi.conceptDetail(slug);
                            setDetail(d);
                          } catch (err) {
                            notifyToast(errText(err), "warn");
                          }
                        }}
                      >
                        详情与证据
                      </button>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      {/* Monthly Concept Trend */}
      {trendMonths.length >= 2 && activeTrendSerie && (
        <MultiSeriesLineChart
          title="高频概念月度提及趋势"
          headerRight={
            <div className="pill-strip">
              {trendSeries.slice(0, 6).map((s) => {
                const sk = String(s.slug ?? "");
                return (
                  <button
                    key={sk}
                    type="button"
                    className={`pill-btn ${
                      String(activeTrendSerie.slug) === sk ? "active" : ""
                    }`}
                    onClick={() => setTrendSlug(sk)}
                  >
                    {String(s.label ?? sk)}
                  </button>
                );
              })}
            </div>
          }
          points={trendMonths.map((m, idx) => ({
            xLabel: m,
            title: `${String(activeTrendSerie.label ?? "")} (${m})`,
            y1: Number(
              ((activeTrendSerie.values as number[]) || [])[idx] ?? 0,
            ),
          }))}
          primary={{
            label: String(activeTrendSerie.label ?? "提及次数"),
            color: "#06b6d4",
            unit: "次",
            format: (v) => String(Math.round(v)),
          }}
          dualAxis={false}
          height={196}
        />
      )}

      {/* Co-occurrence & Public Candidate Queue */}
      <div className="srv-grid-2">
        <div className="data-table-wrap">
          <div className="srv-table-headbar">
            <span className="srv-table-title tcer-num">
              概念共现网络（归一化点互信息 NPMI）
            </span>
          </div>
          {coocc.length === 0 ? (
            <div
              style={{
                padding: 16,
                color: "var(--fg-secondary)",
                fontSize: 12.5,
              }}
            >
              当前共现样本积累中（同一语段共现 ≥3 次后展示）。
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>概念 A</th>
                  <th>概念 B</th>
                  <th className="num">共现语段</th>
                  <th className="num">关联强度 (NPMI)</th>
                </tr>
              </thead>
              <tbody>
                {coocc.slice(0, 15).map((e, idx) => {
                  const aSlug = String(e.a ?? "");
                  const bSlug = String(e.b ?? "");
                  const npmi = Number(e.npmi ?? 0);
                  return (
                    <tr key={idx}>
                      <td style={{ fontWeight: 600 }}>
                        {String(e.a_label ?? slugToLabel.get(aSlug) ?? aSlug)}
                      </td>
                      <td style={{ fontWeight: 600 }}>
                        {String(e.b_label ?? slugToLabel.get(bSlug) ?? bSlug)}
                      </td>
                      <td className="num">
                        {String(e.count ?? e.sessions ?? 0)}
                      </td>
                      <td className="num">
                        <div className="srv-share-cell">
                          <span className="tcer-num">{npmi.toFixed(2)}</span>
                          <div className="srv-share-track">
                            <div
                              className="srv-share-fill"
                              style={{
                                width: `${Math.max(4, Math.min(100, Math.max(0, npmi) * 100))}%`,
                                background: "#06b6d4",
                              }}
                            />
                          </div>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>

        <div className="data-table-wrap">
          <div className="srv-table-headbar">
            <span className="srv-table-title tcer-num">
              跨成员候选新词队列（满足 ≥3 人且跨 ≥2 项目）
            </span>
          </div>
          {candidates.length === 0 ? (
            <div
              style={{
                padding: 16,
                color: "var(--fg-secondary)",
                fontSize: 12.5,
              }}
            >
              暂无满足跨成员跨项目公共披露门槛的候选新词。
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>候选词面</th>
                  <th className="num">人数/项目</th>
                  <th className="num">显著度 (G²)</th>
                  <th>操作</th>
                </tr>
              </thead>
              <tbody>
                {candidates.slice(0, 15).map((cand, idx) => {
                  const surf = String(cand.surface ?? "");
                  return (
                    <tr key={idx}>
                      <td>
                        <div style={{ fontWeight: 600 }}>{surf}</div>
                        {Boolean(cand.nearest_label) && (
                          <div
                            style={{
                              fontSize: 11,
                              color: "var(--fg-muted)",
                            }}
                          >
                            相近概念：{String(cand.nearest_label)}
                          </div>
                        )}
                      </td>
                      <td className="num">
                        {String(cand.n_persons ?? cand.persons ?? 0)} 人 /{" "}
                        {String(cand.n_projects ?? 0)} 项
                      </td>
                      <td className="num">{Number(cand.g2 ?? 0).toFixed(1)}</td>
                      <td>
                        <div style={{ display: "flex", gap: 6 }}>
                          <button
                            type="button"
                            className="btn btn-xs btn-primary"
                            onClick={async () => {
                              try {
                                await serverApi.conceptsPost("/candidate", {
                                  surface: surf,
                                  action: "nominate",
                                });
                                load();
                              } catch (err) {
                                notifyToast(errText(err), "warn");
                              }
                            }}
                          >
                            提名
                          </button>
                          {canReview && (
                            <button
                              type="button"
                              className="btn btn-xs btn-danger"
                              onClick={async () => {
                                try {
                                  await serverApi.conceptsPost("/candidate", {
                                    surface: surf,
                                    action: "reject",
                                  });
                                  load();
                                } catch (err) {
                                  notifyToast(errText(err), "warn");
                                }
                              }}
                            >
                              驳回
                            </button>
                          )}
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>
      </div>

      {/* Structured Concept Detail Drawer (Replaces raw JSON dump) */}
      <Drawer
        open={detail !== null}
        title={`概念基线详情：${String(
          detailEntry?.pref_label ??
            detailEntry?.label ??
            detailSlug,
        )}`}
        onClose={() => setDetail(null)}
      >
        {detail && detailEntry && (
          <div className="srv-stack">
            <div className="card">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 8,
                  marginBottom: 8,
                  flexWrap: "wrap",
                }}
              >
                <Badge tone="orch">{detailSlug}</Badge>
                {Boolean(detailEntry.term_en) && (
                  <Badge tone="neutral">{String(detailEntry.term_en)}</Badge>
                )}
                <Badge tone="neutral">{mdaLabel(detailEntry.mda_layer)}</Badge>
                <Badge tone="success">
                  {statusText(detailConceptRow?.status ?? "active")} v
                  {String(detailConceptRow?.version ?? 1)}
                </Badge>
                {Boolean(detailConceptRow?.owner) && (
                  <Badge tone="native">
                    负责人：{String(detailConceptRow?.owner)}
                  </Badge>
                )}
              </div>

              <div style={{ fontSize: 13.5, lineHeight: 1.65 }}>
                {String(detailEntry.definition || "暂无标准定义")}
              </div>

              {Array.isArray(detailEntry.alt_labels) &&
                detailEntry.alt_labels.length > 0 && (
                  <div
                    style={{
                      marginTop: 8,
                      fontSize: 12,
                      color: "var(--fg-secondary)",
                    }}
                  >
                    常见同义叫法：
                    {(detailEntry.alt_labels as string[]).join("、")}
                  </div>
                )}
            </div>

            <div className="kpi-grid">
              <KpiCard
                label="团队提及次数"
                value={String(detailStats.uses ?? 0)}
              />
              <KpiCard
                label="覆盖成员 / 项目"
                value={`${String(detailStats.persons ?? 0)} / ${String(detailStats.projects ?? 0)}`}
              />
              <KpiCard
                label="累计误读事件"
                value={String(detailStats.misreads ?? 0)}
              />
              <KpiCard
                label="基准文档引用"
                value={String(detailStats.doc_mentions ?? 0)}
              />
            </div>

            {/* Per-Function Renderings */}
            {Boolean(
              detailEntry.renderings &&
                typeof detailEntry.renderings === "object" &&
                Object.keys(detailEntry.renderings as object).length > 0,
            ) && (
              <div className="card">
                <div style={{ fontWeight: 600, marginBottom: 8 }}>
                  各职能等价协作表述
                </div>
                <div
                  style={{ display: "flex", flexDirection: "column", gap: 6 }}
                >
                  {Object.entries(
                    detailEntry.renderings as Record<string, unknown>,
                  ).map(([rk, text]) => (
                    <div
                      key={rk}
                      style={{
                        display: "flex",
                        alignItems: "baseline",
                        gap: 8,
                        fontSize: 12.5,
                      }}
                    >
                      <Badge tone="orch">{roleShortLabel(rk)}</Badge>
                      <span>{String(text ?? "")}</span>
                    </div>
                  ))}
                </div>
              </div>
            )}

            {/* Misconceptions (Fixed `m.actual` field!) */}
            {Array.isArray(detailEntry.misconceptions) &&
              detailEntry.misconceptions.length > 0 && (
                <div className="card">
                  <div style={{ fontWeight: 600, marginBottom: 8 }}>
                    常见误解与反例边界
                  </div>
                  <div
                    style={{ display: "flex", flexDirection: "column", gap: 8 }}
                  >
                    {(
                      detailEntry.misconceptions as Record<string, unknown>[]
                    ).map((m, i) => (
                      <div
                        key={i}
                        className="srv-rail-card srv-rail-warn"
                        style={{ fontSize: 12.5 }}
                      >
                        {Boolean(m.role) && (
                          <div>
                            <Badge tone="neutral">
                              {roleShortLabel(m.role)}视角
                            </Badge>
                          </div>
                        )}
                        <div style={{ color: "#fca5a5" }}>
                          ✕ 不是：{String(m.wrong ?? "")}
                        </div>
                        <div style={{ color: "#86efac" }}>
                          ✓ 实际是：{String(m.actual ?? m.right ?? "")}
                        </div>
                      </div>
                    ))}
                  </div>
                </div>
              )}

            {/* Function Usage Distribution (R3 gated) */}
            {detailFunctions.length > 0 && (
              <div className="data-table-wrap">
                <div className="srv-table-headbar">
                  <span className="srv-table-title">
                    各职能实际提及分布（不足 3 人自动归并入其他）
                  </span>
                </div>
                <table className="data-table">
                  <thead>
                    <tr>
                      <th>职能</th>
                      <th className="num">人数</th>
                      <th className="num">提及次数</th>
                    </tr>
                  </thead>
                  <tbody>
                    {detailFunctions.map((fn, fi) => (
                      <tr key={fi}>
                        <td>{String(fn.label ?? fn.function)}</td>
                        <td className="num">{String(fn.persons ?? 0)}</td>
                        <td className="num">{String(fn.uses ?? 0)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}

            {/* Disclosed Public Evidence Snippets */}
            <div className="card">
              <div
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "center",
                  marginBottom: 8,
                }}
              >
                <strong>公开脱敏语料证据 ({detailEvidence.length})</strong>
                {Number(detail.evidence_hidden ?? 0) > 0 && (
                  <span
                    className="tcer-num"
                    style={{ fontSize: 11.5, color: "var(--fg-muted)" }}
                  >
                    另有 {String(detail.evidence_hidden)} 条私有会话语段受 R3 保护隐藏
                  </span>
                )}
              </div>
              {detailEvidence.length === 0 ? (
                <div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                  暂无标记为团队公开的语段片段。
                </div>
              ) : (
                <div
                  style={{ display: "flex", flexDirection: "column", gap: 6 }}
                >
                  {detailEvidence.map((ev, ei) => (
                    <div
                      key={ei}
                      style={{
                        padding: "7px 10px",
                        borderRadius: 6,
                        background: "var(--bg-1)",
                        fontSize: 12,
                      }}
                    >
                      <div>{String(ev.text ?? "")}</div>
                      <div
                        className="tcer-num"
                        style={{
                          fontSize: 10.5,
                          color: "var(--fg-muted)",
                          marginTop: 2,
                        }}
                      >
                        {ev.project ? `项目：${String(ev.project)}  ` : ""}
                        {fmtEpochSec(ev.ts)}
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </div>

            {/* Version History */}
            {detailHistory.length > 0 && (
              <div className="data-table-wrap">
                <div className="srv-table-headbar">
                  <span className="srv-table-title tcer-num">
                    基线版本演进记录 ({detailHistory.length})
                  </span>
                </div>
                <table className="data-table">
                  <thead>
                    <tr>
                      <th>版本</th>
                      <th>状态</th>
                      <th>变更人</th>
                      <th>变更说明</th>
                      <th>时间</th>
                    </tr>
                  </thead>
                  <tbody>
                    {detailHistory.map((h, hi) => (
                      <tr key={hi}>
                        <td className="tcer-num">v{String(h.version)}</td>
                        <td>{statusText(h.status)}</td>
                        <td className="tcer-mono">{String(h.changed_by)}</td>
                        <td>{String(h.reason ?? "-")}</td>
                        <td className="tcer-num">
                          {fmtEpochSec(h.changed_at)}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}

            {/* Raise Dispute Form */}
            <div className="card">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 6,
                  fontWeight: 600,
                  marginBottom: 8,
                }}
              >
                <MessageSquareWarning size={14} />
                <span>我认为该基线定义有歧义或需补充边界</span>
              </div>
              {detailDisputes.length > 0 && (
                <div
                  style={{
                    marginBottom: 8,
                    display: "flex",
                    flexDirection: "column",
                    gap: 4,
                    fontSize: 12,
                  }}
                >
                  {detailDisputes.slice(0, 3).map((d, di) => (
                    <div key={di} style={{ color: "var(--fg-secondary)" }}>
                      [{statusText(d.status)}] {String(d.body)}
                      {d.reply ? ` → 回复：${String(d.reply)}` : ""}
                    </div>
                  ))}
                </div>
              )}
              <div style={{ display: "flex", gap: 8 }}>
                <input
                  className="input"
                  style={{ flex: 1 }}
                  placeholder="说明哪处表述容易误导 AI 或跨职能协作…"
                  value={drawerDispute}
                  onChange={(e) => setDrawerDispute(e.target.value)}
                />
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={!drawerDispute.trim()}
                  onClick={async () => {
                    try {
                      await serverApi.conceptsPost("/dispute", {
                        slug: detailSlug,
                        body: drawerDispute.trim(),
                      });
                      setDrawerDispute("");
                      setDrawerMsg("质疑已提交，已进入概念治理待回复队列");
                      const refreshed =
                        await serverApi.conceptDetail(detailSlug);
                      setDetail(refreshed);
                    } catch (err) {
                      setDrawerMsg(errText(err));
                    }
                  }}
                >
                  提交质疑
                </button>
              </div>
              {drawerMsg && (
                <div
                  style={{ marginTop: 6, fontSize: 12, color: "#86efac" }}
                >
                  {drawerMsg}
                </div>
              )}
            </div>
          </div>
        )}
      </Drawer>
    </div>
  );
}

/* ==========================================================================
   3. 概念诊断 (Manager Concept Misread Cost & Clustered Bootstrap CI — R3 ≥5)
   ========================================================================== */

export function ConceptsDiagView() {
  const [data, setData] = useState<Record<string, unknown> | null>(null);
  const [extraEffects, setExtraEffects] = useState<Record<string, unknown>[]>(
    [],
  );
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    serverApi
      .conceptsDiagnosis()
      .then(setData)
      .catch((err) => setError(errText(err)));
    serverApi
      .conceptsInterventions()
      .then((res) => setExtraEffects(res.effects || []))
      .catch(() => {});
  }, []);

  if (error) {
    return <EmptyState title="无法访问概念管理诊断" description={error} />;
  }
  if (!data) return <div className="card">正在计算团队概念损耗与干预效果…</div>;

  const cov = (data.coverage as Record<string, unknown>) || {};
  const covFns = (cov.functions as Record<string, unknown>[]) || [];

  if (data.insufficient) {
    return (
      <div className="srv-stack">
        <EmptyState
          title="R3 最小聚合人数保护生效中（需 ≥5 名授权成员）"
          description={String(
            data.reason ?? "已授权成员不足 5 人，暂不输出管理诊断结论",
          )}
        />
        <div className="card tcer-num" style={{ fontSize: 12.5 }}>
          当前覆盖进度：已授权分析成员 {String(cov.analysed_persons ?? 0)} / 5
          人，已授权会话 {String(cov.consented ?? 0)} 条（总会话{" "}
          {String(cov.sessions ?? 0)} 条）。
        </div>
      </div>
    );
  }

  const byConcept =
    ((data.misread_concepts ?? data.misread_by_concept) as Record<
      string,
      unknown
    >[]) || [];
  const byProject =
    ((data.misread_projects ?? data.misread_by_project) as Record<
      string,
      unknown
    >[]) || [];
  const effects =
    ((data.context_effects as Record<string, unknown>[] | undefined)?.length
      ? (data.context_effects as Record<string, unknown>[])
      : extraEffects) || [];
  const fidelity = (data.fidelity as Record<string, unknown>[]) || [];
  const crossFn = (data.cross_function as Record<string, unknown>[]) || [];
  const substitutions =
    (data.substitutions as Record<string, unknown>[]) || [];

  const maxConceptCost = Math.max(
    1e-9,
    ...byConcept
      .filter((c) => !c.suppressed)
      .map((c) => Math.max(0, Number(c.cost_usd_est ?? 0))),
  );

  // Symmetric CI domain for Before/After misread rate delta
  let effectMaxAbs = 0.05;
  for (const iv of effects) {
    if (!iv.suppressed && iv.ci_low !== null && iv.ci_low !== undefined) {
      effectMaxAbs = Math.max(
        effectMaxAbs,
        Math.abs(Number(iv.ci_low)),
        Math.abs(Number(iv.ci_high ?? 0)),
      );
    }
  }
  const effSpan = effectMaxAbs * 2.3;

  return (
    <div className="srv-stack">
      {/* R3 Coverage & Function Headcount Banner */}
      <div className="card">
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            flexWrap: "wrap",
            gap: 10,
          }}
        >
          <Badge tone="orch">
            R3 聚合披露门禁：所有分析切片均强制 ≥5 名成员，绝不含个人排行
          </Badge>
          <span
            className="tcer-num"
            style={{
              fontSize: 12,
              color: "var(--fg-secondary)",
              display: "inline-flex",
              gap: 14,
              flexWrap: "wrap",
            }}
          >
            <span>已授权成员 {String(cov.analysed_persons ?? 0)} 人</span>
            <span>
              授权会话 {String(cov.consented ?? 0)} / {String(cov.sessions ?? 0)}{" "}
              条
            </span>
            <span>
              精确回合核算会话 {String(cov.with_turn_stats ?? 0)} 条
            </span>
          </span>
        </div>

        {covFns.length > 0 && (
          <div
            style={{
              marginTop: 10,
              display: "flex",
              gap: 6,
              flexWrap: "wrap",
            }}
          >
            {covFns.map((f, idx) => {
              const enough = Boolean(f.enough);
              return (
                <Badge key={idx} tone={enough ? "native" : "neutral"}>
                  {String(f.label)}：{String(f.n_persons ?? 0)} 人
                  {!enough ? " (<5人仅并入全站)" : ""}
                </Badge>
              );
            })}
          </div>
        )}
      </div>

      {/* Misread Cost by Concept & Project */}
      <div className="srv-grid-2">
        <div className="data-table-wrap">
          <div className="srv-table-headbar">
            <span className="srv-table-title tcer-num">
              高误读损耗概念排行 ({byConcept.length})
            </span>
          </div>
          {byConcept.length === 0 ? (
            <div
              style={{
                padding: 18,
                color: "var(--fg-secondary)",
                fontSize: 12.5,
              }}
            >
              当前暂无触发 ≥5 人同时误读的高损耗概念。
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>概念</th>
                  <th className="num">人数</th>
                  <th className="num">误读/用法</th>
                  <th className="num">误读率</th>
                  <th>上下文状态</th>
                  <th className="num">估算浪费成本</th>
                </tr>
              </thead>
              <tbody>
                {byConcept.map((c, i) => {
                  const sup = Boolean(c.suppressed);
                  const ctx = contextStatusBadge(c.context_status);
                  const costEst = Number(c.cost_usd_est ?? 0);
                  return (
                    <tr key={i}>
                      <td style={{ fontWeight: 600 }}>
                        {String(c.label ?? c.key ?? "-")}
                      </td>
                      {sup ? (
                        <td colSpan={5} className="num">
                          <Badge tone="neutral">R3 隐私隐藏 (&lt;5人)</Badge>
                        </td>
                      ) : (
                        <>
                          <td className="num">{String(c.n_persons ?? 0)}</td>
                          <td className="num">
                            {String(c.events ?? 0)} / {String(c.uses ?? 0)}
                          </td>
                          <td className="num">
                            {c.rate !== null && c.rate !== undefined
                              ? `${(Number(c.rate) * 100).toFixed(1)}%`
                              : "-"}
                          </td>
                          <td>
                            <Badge tone={ctx.tone} title={ctx.tip}>
                              {ctx.label}
                            </Badge>
                          </td>
                          <td className="num">
                            <div className="srv-share-cell">
                              <span className="tcer-num metric-val-cost">
                                {c.cost_usd_est !== null &&
                                c.cost_usd_est !== undefined
                                  ? `$${costEst.toFixed(2)}`
                                  : "不适用"}
                              </span>
                              {c.cost_usd_est !== null && (
                                <div className="srv-share-track">
                                  <div
                                    className="srv-share-fill"
                                    style={{
                                      width: `${Math.max(4, (costEst / maxConceptCost) * 100)}%`,
                                      background: "#f59e0b",
                                    }}
                                  />
                                </div>
                              )}
                            </div>
                          </td>
                        </>
                      )}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>

        <div className="data-table-wrap">
          <div className="srv-table-headbar">
            <span className="srv-table-title tcer-num">
              项目级概念误读损耗分布 ({byProject.length})
            </span>
          </div>
          {byProject.length === 0 ? (
            <div
              style={{
                padding: 18,
                color: "var(--fg-secondary)",
                fontSize: 12.5,
              }}
            >
              当前暂无满足 ≥5 人聚合披露门槛的项目误读切片。
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>项目</th>
                  <th className="num">人数</th>
                  <th className="num">误读事件</th>
                  <th>高频误读概念</th>
                  <th className="num">估算损耗</th>
                </tr>
              </thead>
              <tbody>
                {byProject.map((p, i) => {
                  const sup = Boolean(p.suppressed);
                  return (
                    <tr key={i}>
                      <td style={{ fontWeight: 600 }}>
                        {String(p.label ?? "-")}
                      </td>
                      {sup ? (
                        <td colSpan={4} className="num">
                          <Badge tone="neutral">R3 隐私隐藏 (&lt;5人)</Badge>
                        </td>
                      ) : (
                        <>
                          <td className="num">{String(p.n_persons ?? 0)}</td>
                          <td className="num">{String(p.events ?? 0)}</td>
                          <td
                            style={{
                              fontSize: 12,
                              color: "var(--fg-secondary)",
                            }}
                          >
                            {Array.isArray(p.top_concepts)
                              ? (p.top_concepts as string[]).join("、")
                              : "-"}
                          </td>
                          <td className="num metric-val-cost">
                            {p.cost_usd_est !== null &&
                            p.cost_usd_est !== undefined
                              ? `$${Number(p.cost_usd_est).toFixed(2)}`
                              : "不适用"}
                          </td>
                        </>
                      )}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>
      </div>

      {/* Clustered Bootstrap Before/After Context Intervention Evaluation */}
      {effects.length > 0 && (
        <div className="data-table-wrap">
          <div className="srv-table-headbar">
            <span className="srv-table-title tcer-num">
              上下文规则合入前后误读率重采样对照（按会话聚类 1000 次重采样 95% 区间）
            </span>
          </div>
          <table className="data-table">
            <thead>
              <tr>
                <th>概念（项目）</th>
                <th>T0 锚点来源</th>
                <th className="num">干预前误读率</th>
                <th className="num">干预后误读率</th>
                <th>误读率变化 95% 森林图 (虚线 = 0)</th>
                <th>统计裁决</th>
              </tr>
            </thead>
            <tbody>
              {effects.map((iv, idx) => {
                if (iv.suppressed) {
                  return (
                    <tr key={idx}>
                      <td style={{ fontWeight: 600 }}>
                        {String(iv.label ?? iv.key ?? "-")}
                      </td>
                      <td colSpan={5} className="num">
                        <Badge tone="neutral">R3 隐私隐藏 (&lt;5人)</Badge>
                      </td>
                    </tr>
                  );
                }

                const preRate = iv.pre_rate ?? iv.before_rate;
                const postRate = iv.post_rate ?? iv.after_rate;
                const vd = verdictMeta(iv.verdict);
                const hasCi =
                  iv.ci_low !== null &&
                  iv.ci_low !== undefined &&
                  iv.ci_high !== null &&
                  iv.ci_high !== undefined;
                const lo = hasCi ? Number(iv.ci_low) : 0;
                const hi = hasCi ? Number(iv.ci_high) : 0;
                const delta =
                  iv.delta !== null && iv.delta !== undefined
                    ? Number(iv.delta)
                    : 0;

                const pos = (v: number) =>
                  Math.max(
                    2,
                    Math.min(
                      98,
                      ((v + effSpan / 2) / (effSpan || 1)) * 100,
                    ),
                  );
                const barColor =
                  hasCi && hi < 0
                    ? "#22c55e"
                    : hasCi && lo > 0
                      ? "#ef4444"
                      : "#64748b";

                return (
                  <tr key={idx}>
                    <td style={{ fontWeight: 600 }}>
                      {String(iv.label ?? iv.project ?? "-")}
                    </td>
                    <td>
                      <Badge tone="neutral">
                        {iv.t0_source === "manual" ? "人工登记" : "自动探测"}
                      </Badge>
                    </td>
                    <td className="num">
                      {preRate !== null && preRate !== undefined
                        ? `${(Number(preRate) * 100).toFixed(1)}%`
                        : "-"}
                      {iv.pre_uses !== undefined && (
                        <span
                          style={{
                            fontSize: 10.5,
                            color: "var(--fg-muted)",
                            marginLeft: 4,
                          }}
                        >
                          (n={String(iv.pre_uses)})
                        </span>
                      )}
                    </td>
                    <td className="num">
                      {postRate !== null && postRate !== undefined
                        ? `${(Number(postRate) * 100).toFixed(1)}%`
                        : "-"}
                      {iv.post_uses !== undefined && (
                        <span
                          style={{
                            fontSize: 10.5,
                            color: "var(--fg-muted)",
                            marginLeft: 4,
                          }}
                        >
                          (n={String(iv.post_uses)})
                        </span>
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
                                left: `${pos(lo)}%`,
                                width: `${Math.max(2, pos(hi) - pos(lo))}%`,
                                background: barColor,
                              }}
                            />
                            <div
                              className="srv-forest-point"
                              style={{
                                left: `calc(${pos(delta)}% - 3.5px)`,
                                background: "#ffffff",
                              }}
                            />
                          </div>
                          <div className="srv-forest-meta">
                            <span>
                              [{(lo * 100).toFixed(1)}%, {(hi * 100).toFixed(1)}
                              %]
                            </span>
                            <span>
                              Δ {delta > 0 ? "+" : ""}
                              {(delta * 100).toFixed(1)}%
                            </span>
                          </div>
                        </div>
                      ) : (
                        <span style={{ color: "var(--fg-muted)", fontSize: 11.5 }}>
                          前后各需 ≥8 次提及且 ≥2 会话
                        </span>
                      )}
                    </td>
                    <td>
                      <Badge tone={vd.tone}>{vd.label}</Badge>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      {/* AI<->AI Subagent Term Fidelity, Cross-Function Shared Terms & AI Substitutions */}
      {(fidelity.length > 0 ||
        crossFn.length > 0 ||
        substitutions.length > 0) && (
        <div className="srv-grid-2">
          {fidelity.length > 0 && (
            <div className="data-table-wrap">
              <div className="srv-table-headbar">
                <span className="srv-table-title tcer-num">
                  AI↔AI 子代理派发术语保真度 ({fidelity.length})
                </span>
              </div>
              <table className="data-table">
                <thead>
                  <tr>
                    <th>项目</th>
                    <th className="num">涉及人数</th>
                    <th className="num">子代理派发次数</th>
                    <th className="num">标准术语保留率</th>
                  </tr>
                </thead>
                <tbody>
                  {fidelity.map((f, fi) => (
                    <tr key={fi}>
                      <td style={{ fontWeight: 600 }}>{String(f.label)}</td>
                      {f.suppressed ? (
                        <td colSpan={3} className="num">
                          <Badge tone="neutral">R3 隐私隐藏 (&lt;5人)</Badge>
                        </td>
                      ) : (
                        <>
                          <td className="num">{String(f.n_persons ?? 0)}</td>
                          <td className="num">{String(f.dispatches ?? 0)}</td>
                          <td className="num">
                            {f.ratio !== null && f.ratio !== undefined
                              ? `${(Number(f.ratio) * 100).toFixed(1)}%`
                              : "-"}
                          </td>
                        </>
                      )}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}

          {crossFn.length > 0 && (
            <div className="data-table-wrap">
              <div className="srv-table-headbar">
                <span className="srv-table-title tcer-num">
                  同项目跨职能共用术语监控 ({crossFn.length})
                </span>
              </div>
              <table className="data-table">
                <thead>
                  <tr>
                    <th>概念</th>
                    <th>项目</th>
                    <th>共用职能</th>
                    <th className="num">误读率</th>
                  </tr>
                </thead>
                <tbody>
                  {crossFn.map((cf, ci) => (
                    <tr key={ci}>
                      <td style={{ fontWeight: 600 }}>{String(cf.label)}</td>
                      {cf.suppressed ? (
                        <td colSpan={3} className="num">
                          <Badge tone="neutral">R3 隐私隐藏 (&lt;5人)</Badge>
                        </td>
                      ) : (
                        <>
                          <td>{String(cf.project ?? "-")}</td>
                          <td style={{ fontSize: 12 }}>
                            {Array.isArray(cf.functions)
                              ? (cf.functions as string[]).join("、")
                              : "-"}
                          </td>
                          <td className="num">
                            {cf.misread_rate !== null &&
                            cf.misread_rate !== undefined
                              ? `${(Number(cf.misread_rate) * 100).toFixed(1)}%`
                              : "-"}
                          </td>
                        </>
                      )}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

/* ==========================================================================
   4. 概念治理 (Proposals, Disputes Clarification, Termbase Diff & Documents)
   ========================================================================== */

export function ConceptsAdminView({
  isAdmin,
  currentUsername,
}: {
  isAdmin: boolean;
  currentUsername?: string;
}) {
  const [proposals, setProposals] = useState<Record<string, unknown>[]>([]);
  const [canReview, setCanReview] = useState(false);
  const [disputes, setDisputes] = useState<Record<string, unknown>[]>([]);
  const [docs, setDocs] = useState<Record<string, unknown>[]>([]);
  const [docKinds, setDocKinds] = useState<Record<string, string>>({});

  // Propose modal
  const [propOpen, setPropOpen] = useState(false);
  const [slug, setSlug] = useState("");
  const [prefLabel, setPrefLabel] = useState("");
  const [termEn, setTermEn] = useState("");
  const [mdaLayer, setMdaLayer] = useState("mechanics");
  const [altLabelsStr, setAltLabelsStr] = useState("");
  const [definition, setDefinition] = useState("");
  const [miscWrong, setMiscWrong] = useState("");
  const [miscActual, setMiscActual] = useState("");
  const [reason, setReason] = useState("");

  // Dispute resolve modal
  const [resolvingDispute, setResolvingDispute] = useState<Record<
    string,
    unknown
  > | null>(null);
  const [disputeReply, setDisputeReply] = useState("");
  const [appendWrong, setAppendWrong] = useState("");
  const [appendActual, setAppendActual] = useState("");

  // Import JSON & preview result
  const [importJson, setImportJson] = useState("");
  const [importResult, setImportResult] = useState<Record<
    string,
    unknown
  > | null>(null);
  const [docTitle, setDocTitle] = useState("");
  const [docKind, setDocKind] = useState("glossary");
  const [docText, setDocText] = useState("");
  const [statusMsg, setStatusMsg] = useState<string | null>(null);

  const load = () => {
    serverApi
      .conceptsProposals("all")
      .then((res) => {
        setProposals(res.proposals || []);
        setCanReview(res.can_review);
      })
      .catch(() => {});
    serverApi
      .conceptsDisputes()
      .then((res) => setDisputes(res.disputes || []))
      .catch(() => {});
    serverApi
      .conceptsDocuments()
      .then((res) => {
        setDocs(res.documents || []);
        setDocKinds(res.kinds || {});
      })
      .catch(() => {});
  };

  useEffect(() => {
    load();
  }, []);

  return (
    <div className="srv-stack">
      <div
        className="card"
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          flexWrap: "wrap",
          gap: 10,
        }}
      >
        <div>
          <strong>团队概念提案审批、质疑澄清与语料治理</strong>
          <div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
            支持发起词条变更提案、异人交叉评审（禁止自批）、基线质疑反哺误解边界、术语库差异预检导入与文档语料管理。
          </div>
        </div>
        <div style={{ display: "flex", gap: 8 }}>
          <button
            type="button"
            className="btn"
            onClick={async () => {
              try {
                const tb = await serverApi.conceptsExportTermbase(true);
                const blob = new Blob([JSON.stringify(tb, null, 2)], {
                  type: "application/json",
                });
                const url = URL.createObjectURL(blob);
                const a = document.createElement("a");
                a.href = url;
                a.download = "team-termbase.json";
                a.click();
                setTimeout(() => URL.revokeObjectURL(url), 1000);
              } catch (err) {
                setStatusMsg(errText(err));
                notifyToast(errText(err), "warn");
              }
            }}
          >
            导出团队术语库 JSON
          </button>
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => setPropOpen(true)}
          >
            + 发起概念提案
          </button>
        </div>
      </div>

      {statusMsg && (
        <div className="srv-rail-card srv-rail-orch" style={{ fontSize: 12.5 }}>
          {statusMsg}
        </div>
      )}

      {/* Proposals Queue */}
      <div className="data-table-wrap">
        <div className="srv-table-headbar">
          <span className="srv-table-title tcer-num">
            概念变更提案队列 ({proposals.length})
          </span>
        </div>
        {proposals.length === 0 ? (
          <div
            style={{
              padding: 18,
              fontSize: 12.5,
              color: "var(--fg-secondary)",
            }}
          >
            暂无待审或历史变更提案。
          </div>
        ) : (
          <table className="data-table">
            <thead>
              <tr>
                <th>编号</th>
                <th>概念标识与名称</th>
                <th>动作</th>
                <th>提案人</th>
                <th>定义摘要与理由</th>
                <th>状态</th>
                <th>评审操作</th>
              </tr>
            </thead>
            <tbody>
              {proposals.map((p) => {
                const pid = Number(p.id);
                const st = String(p.status ?? "open");
                const proposer = String(p.proposed_by ?? p.author ?? "");
                const entryObj = (p.entry as Record<string, unknown>) || {};
                const isSelf =
                  Boolean(currentUsername) && proposer === currentUsername;
                return (
                  <tr key={pid}>
                    <td className="tcer-num">#{pid}</td>
                    <td>
                      <div style={{ fontWeight: 600 }}>
                        {String(entryObj.pref_label ?? p.slug ?? "")}
                      </div>
                      <div
                        className="tcer-mono"
                        style={{ fontSize: 11, color: "var(--fg-muted)" }}
                      >
                        {String(p.slug ?? "")}
                      </div>
                    </td>
                    <td>{actionLabel(p.action)}</td>
                    <td className="tcer-mono">{proposer || "-"}</td>
                    <td style={{ maxWidth: 340 }}>
                      {Boolean(entryObj.definition) && (
                        <div style={{ fontSize: 12 }}>
                          {String(entryObj.definition)}
                        </div>
                      )}
                      {Boolean(p.reason) && (
                        <div
                          style={{
                            fontSize: 11.5,
                            color: "var(--fg-secondary)",
                          }}
                        >
                          理由：{String(p.reason)}
                        </div>
                      )}
                      {Boolean(p.decision_note) && (
                        <div
                          style={{ fontSize: 11, color: "var(--fg-muted)" }}
                        >
                          评审意见：{String(p.decision_note)}
                        </div>
                      )}
                    </td>
                    <td>
                      <Badge
                        tone={
                          st === "approved"
                            ? "success"
                            : st === "rejected"
                              ? "danger"
                              : "warn"
                        }
                      >
                        {statusText(st)}
                      </Badge>
                    </td>
                    <td>
                      {canReview && st === "open" && !isSelf && (
                        <div style={{ display: "flex", gap: 6 }}>
                          <button
                            type="button"
                            className="btn btn-xs btn-primary"
                            onClick={async () => {
                              try {
                                await serverApi.conceptsPost("/decide", {
                                  id: pid,
                                  approve: true,
                                  note: "审核通过",
                                });
                                load();
                              } catch (err) {
                                setStatusMsg(errText(err));
                              }
                            }}
                          >
                            批准生效
                          </button>
                          <button
                            type="button"
                            className="btn btn-xs btn-danger"
                            onClick={async () => {
                              try {
                                await serverApi.conceptsPost("/decide", {
                                  id: pid,
                                  approve: false,
                                  note: "请补充清晰定义与常见误解反例边界后再提交",
                                });
                                load();
                              } catch (err) {
                                setStatusMsg(errText(err));
                              }
                            }}
                          >
                            退回
                          </button>
                        </div>
                      )}
                      {canReview && st === "open" && isSelf && (
                        <span
                          style={{ fontSize: 11, color: "var(--fg-muted)" }}
                        >
                          需其他评审员交叉审批
                        </span>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      {/* Disputes Queue */}
      {disputes.length > 0 && (
        <div className="data-table-wrap">
          <div className="srv-table-headbar">
            <span className="srv-table-title tcer-num">
              基线定义质疑与澄清队列 ({disputes.length})
            </span>
          </div>
          <table className="data-table">
            <thead>
              <tr>
                <th>编号</th>
                <th>概念</th>
                <th>发起人</th>
                <th>质疑内容</th>
                <th>状态与回复</th>
                <th>处理</th>
              </tr>
            </thead>
            <tbody>
              {disputes.map((d) => {
                const did = Number(d.id);
                const st = String(d.status ?? "open");
                return (
                  <tr key={did}>
                    <td className="tcer-num">#{did}</td>
                    <td className="tcer-mono">{String(d.slug)}</td>
                    <td className="tcer-mono">{String(d.raised_by)}</td>
                    <td style={{ maxWidth: 320 }}>{String(d.body)}</td>
                    <td>
                      <Badge
                        tone={
                          st === "accepted"
                            ? "success"
                            : st === "rejected"
                              ? "danger"
                              : "warn"
                        }
                      >
                        {statusText(st)}
                      </Badge>
                      {Boolean(d.reply) && (
                        <div
                          style={{
                            fontSize: 11.5,
                            color: "var(--fg-secondary)",
                            marginTop: 2,
                          }}
                        >
                          {String(d.reply)}
                        </div>
                      )}
                    </td>
                    <td>
                      {canReview && st === "open" && (
                        <button
                          type="button"
                          className="btn btn-xs btn-primary"
                          onClick={() => {
                            setResolvingDispute(d);
                            setDisputeReply("");
                            setAppendWrong("");
                            setAppendActual("");
                          }}
                        >
                          回复与沉淀边界
                        </button>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      {/* Termbase JSON Import & Document Upload */}
      <div className="srv-grid-2">
        <div className="card">
          <div className="card-header">
            <h3 className="card-title">导入桌面端术语库 JSON（支持差异预检）</h3>
          </div>
          <textarea
            className="textarea"
            style={{ width: "100%", marginBottom: 8 }}
            placeholder='粘贴 termbase.json 内容 ({"terms": [...]})…'
            value={importJson}
            onChange={(e) => setImportJson(e.target.value)}
          />
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              className="btn"
              disabled={!importJson.trim()}
              onClick={async () => {
                try {
                  const parsed = JSON.parse(importJson);
                  const res = await serverApi.conceptsPost("/termbase/import", {
                    termbase: parsed,
                    dry_run: true,
                  });
                  setImportResult(res);
                } catch (err) {
                  setStatusMsg(`导入预检失败：${errText(err)}`);
                }
              }}
            >
              预检变更差异
            </button>
            <button
              type="button"
              className="btn btn-primary"
              disabled={!importJson.trim()}
              onClick={async () => {
                try {
                  const parsed = JSON.parse(importJson);
                  const res = await serverApi.conceptsPost("/termbase/import", {
                    termbase: parsed,
                    apply: isAdmin,
                    dry_run: false,
                  });
                  setImportResult(res);
                  setStatusMsg(
                    isAdmin
                      ? `管理员直接生效导入完成：已应用 ${String(res.applied ?? 0)} 项，无变化 ${String(res.unchanged ?? 0)} 项`
                      : `已生成 ${String(res.proposed ?? 0)} 条变更提案等待评审`,
                  );
                  load();
                } catch (err) {
                  setStatusMsg(`导入失败：${errText(err)}`);
                }
              }}
            >
              {isAdmin ? "管理员直接生效入库" : "转为变更提案导入"}
            </button>
          </div>

          {importResult && (
            <div
              className="srv-rail-card srv-rail-info tcer-num"
              style={{ marginTop: 10, fontSize: 12 }}
            >
              <div>
                预检/导入统计：待入库{" "}
                {String(
                  Number(importResult.applied ?? 0) +
                    Number(importResult.proposed ?? 0),
                )}{" "}
                条，无变化 {String(importResult.unchanged ?? 0)} 条，校验错误{" "}
                {String(
                  Array.isArray(importResult.errors)
                    ? importResult.errors.length
                    : 0,
                )}{" "}
                条。
              </div>
              {Array.isArray(importResult.diffs) &&
                importResult.diffs.length > 0 && (
                  <div style={{ color: "var(--fg-secondary)" }}>
                    变更明细：
                    {(importResult.diffs as Record<string, unknown>[])
                      .slice(0, 8)
                      .map(
                        (d) =>
                          `${String(d.label ?? d.slug)} (${actionLabel(d.action)})`,
                      )
                      .join("、")}
                  </div>
                )}
              {Array.isArray(importResult.errors) &&
                importResult.errors.map((er, ei) => (
                  <div key={ei} style={{ color: "#fca5a5" }}>
                    {String(er)}
                  </div>
                ))}
            </div>
          )}
        </div>

        <div className="card">
          <div className="card-header">
            <h3 className="card-title">
              上传团队基准文档（已收录 {docs.length} 份）
            </h3>
          </div>
          <div style={{ display: "flex", gap: 8, marginBottom: 8 }}>
            <select
              className="select"
              value={docKind}
              onChange={(e) => setDocKind(e.target.value)}
            >
              {Object.entries(docKinds).map(([k, lbl]) => (
                <option key={k} value={k}>
                  {lbl}
                </option>
              ))}
            </select>
            <input
              className="input"
              style={{ flex: 1 }}
              placeholder="文档标题…"
              value={docTitle}
              onChange={(e) => setDocTitle(e.target.value)}
            />
          </div>
          <textarea
            className="textarea"
            style={{ width: "100%", marginBottom: 8 }}
            placeholder="粘贴文档正文（入库时自动执行 11 类隐私正则脱敏并参与概念共现与新词挖掘）…"
            value={docText}
            onChange={(e) => setDocText(e.target.value)}
          />
          <button
            type="button"
            className="btn btn-primary"
            disabled={!docTitle.trim() || !docText.trim()}
            onClick={async () => {
              try {
                await serverApi.conceptsPost("/documents", {
                  kind: docKind,
                  title: docTitle,
                  text: docText,
                  visibility: "public",
                });
                setDocTitle("");
                setDocText("");
                load();
              } catch (err) {
                setStatusMsg(errText(err));
              }
            }}
          >
            上传基准文档
          </button>

          {docs.length > 0 && (
            <div
              style={{
                marginTop: 10,
                display: "flex",
                flexDirection: "column",
                gap: 5,
              }}
            >
              {docs.slice(0, 6).map((d) => (
                <div
                  key={String(d.id)}
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    fontSize: 12,
                    padding: "5px 8px",
                    borderRadius: 6,
                    background: "var(--bg-1)",
                  }}
                >
                  <span>
                    <Badge tone="neutral">
                      {docKinds[String(d.kind)] ?? String(d.kind)}
                    </Badge>{" "}
                    <strong>{String(d.title)}</strong>
                  </span>
                  <button
                    type="button"
                    className="btn btn-xs btn-ghost"
                    title="删除该文档"
                    onClick={async () => {
                      try {
                        await serverApi.conceptsPost("/documents/delete", {
                          id: Number(d.id),
                        });
                        load();
                      } catch (err) {
                        setStatusMsg(errText(err));
                      }
                    }}
                  >
                    <Trash2 size={12} />
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>
      </div>

      {/* Create/Update Proposal Modal */}
      <Modal
        open={propOpen}
        title="发起新概念或基线修订提案"
        onClose={() => setPropOpen(false)}
        footer={
          <>
            <button
              type="button"
              className="btn"
              onClick={() => setPropOpen(false)}
            >
              取消
            </button>
            <button
              type="button"
              className="btn btn-primary"
              onClick={async () => {
                try {
                  const alts = altLabelsStr
                    .split(/[,，、]+/)
                    .map((s) => s.trim())
                    .filter(Boolean);
                  const misconceptions =
                    miscWrong.trim() && miscActual.trim()
                      ? [
                          {
                            wrong: miscWrong.trim(),
                            actual: miscActual.trim(),
                          },
                        ]
                      : [];
                  await serverApi.conceptsPost("/propose", {
                    entry: {
                      slug: slug.trim(),
                      pref_label: prefLabel.trim(),
                      term_en: termEn.trim(),
                      alt_labels: alts,
                      definition: definition.trim(),
                      misconceptions,
                      status: "active",
                      mda_layer: mdaLayer,
                    },
                    reason: reason.trim(),
                  });
                  setPropOpen(false);
                  setSlug("");
                  setPrefLabel("");
                  setTermEn("");
                  setAltLabelsStr("");
                  setDefinition("");
                  setMiscWrong("");
                  setMiscActual("");
                  setReason("");
                  load();
                } catch (err) {
                  setStatusMsg(errText(err));
                }
              }}
            >
              提交提案
            </button>
          </>
        }
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <div style={{ display: "flex", gap: 8 }}>
            <input
              className="input"
              style={{ flex: 1 }}
              placeholder="概念标识（小写连字符，如 hot-update）"
              value={slug}
              onChange={(e) => setSlug(e.target.value)}
            />
            <select
              className="select"
              value={mdaLayer}
              onChange={(e) => setMdaLayer(e.target.value)}
            >
              <option value="mechanics">机制层</option>
              <option value="dynamics">动态层</option>
              <option value="aesthetics">体验层</option>
              <option value="cross">跨层</option>
            </select>
          </div>
          <div style={{ display: "flex", gap: 8 }}>
            <input
              className="input"
              style={{ flex: 1 }}
              placeholder="标准中文名称（如 热更）"
              value={prefLabel}
              onChange={(e) => setPrefLabel(e.target.value)}
            />
            <input
              className="input"
              style={{ flex: 1 }}
              placeholder="英文对照（可选，如 Hot Update）"
              value={termEn}
              onChange={(e) => setTermEn(e.target.value)}
            />
          </div>
          <input
            className="input"
            placeholder="常见同义叫法（可选，用顿号分隔，如 热更新、在线热更）"
            value={altLabelsStr}
            onChange={(e) => setAltLabelsStr(e.target.value)}
          />
          <textarea
            className="textarea"
            placeholder="一句话权威定义（聚焦代码外无法直接推导的业务专有边界）…"
            value={definition}
            onChange={(e) => setDefinition(e.target.value)}
          />
          <div style={{ display: "flex", gap: 8 }}>
            <input
              className="input"
              style={{ flex: 1 }}
              placeholder="常见误解反例（可选：不是什么…）"
              value={miscWrong}
              onChange={(e) => setMiscWrong(e.target.value)}
            />
            <input
              className="input"
              style={{ flex: 1 }}
              placeholder="实际正解（可选：实际是什么…）"
              value={miscActual}
              onChange={(e) => setMiscActual(e.target.value)}
            />
          </div>
          <input
            className="input"
            placeholder="提案背景或修订理由…"
            value={reason}
            onChange={(e) => setReason(e.target.value)}
          />
        </div>
      </Modal>

      {/* Resolve Dispute & Precipitate Misconception Modal */}
      <Modal
        open={resolvingDispute !== null}
        title={`处理基线质疑 #${String(resolvingDispute?.id ?? "")}（${String(resolvingDispute?.slug ?? "")}）`}
        onClose={() => setResolvingDispute(null)}
        footer={
          <>
            <button
              type="button"
              className="btn btn-danger"
              disabled={!disputeReply.trim()}
              onClick={async () => {
                if (!resolvingDispute) return;
                try {
                  await serverApi.conceptsPost("/dispute/resolve", {
                    id: Number(resolvingDispute.id),
                    accept: false,
                    reply: disputeReply.trim(),
                  });
                  setResolvingDispute(null);
                  load();
                } catch (err) {
                  setStatusMsg(errText(err));
                }
              }}
            >
              驳回并回复说明
            </button>
            <button
              type="button"
              className="btn btn-primary"
              disabled={!disputeReply.trim()}
              onClick={async () => {
                if (!resolvingDispute) return;
                try {
                  const payload: Record<string, unknown> = {
                    id: Number(resolvingDispute.id),
                    accept: true,
                    reply: disputeReply.trim(),
                  };
                  if (appendWrong.trim()) {
                    payload.append_misconception = {
                      wrong: appendWrong.trim(),
                      actual: appendActual.trim() || disputeReply.trim(),
                    };
                  }
                  const res = await serverApi.conceptsPost(
                    "/dispute/resolve",
                    payload,
                  );
                  setResolvingDispute(null);
                  if (res.proposal_id) {
                    setStatusMsg(
                      `质疑已采纳，并已自动生成补充误解边界提案 #${String(res.proposal_id)}`,
                    );
                  }
                  load();
                } catch (err) {
                  setStatusMsg(errText(err));
                }
              }}
            >
              采纳澄清（可选沉淀至误解边界）
            </button>
          </>
        }
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <div className="srv-rail-card srv-rail-warn" style={{ fontSize: 12.5 }}>
            成员质疑：{String(resolvingDispute?.body ?? "")}
          </div>
          <textarea
            className="textarea"
            placeholder="必填：回复澄清说明（驳回亦须说明理由）…"
            value={disputeReply}
            onChange={(e) => setDisputeReply(e.target.value)}
          />
          <div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
            可选：一键将该澄清反哺为词条常见误解反例（自动生成修订提案）：
          </div>
          <input
            className="input"
            placeholder="常见误解表述（不是：…）"
            value={appendWrong}
            onChange={(e) => setAppendWrong(e.target.value)}
          />
          <input
            className="input"
            placeholder="团队正解边界（实际是：…，留空则复用上方回复）"
            value={appendActual}
            onChange={(e) => setAppendActual(e.target.value)}
          />
        </div>
      </Modal>
    </div>
  );
}

/* ==========================================================================
   5. 系统管理视图：聚合别名 (Aliases) / 长期令牌 (Tokens) / 权限职能与停用词 (RBAC)
   ========================================================================== */

export function SettingsAndAdminViews({
  tab,
  isAdmin,
}: {
  tab: "aliases" | "rbac" | "tokens";
  isAdmin: boolean;
}) {
  // Aliases state
  const [aliasKind, setAliasKind] = useState<"project" | "model" | "person">(
    "project",
  );
  const [aliases, setAliases] = useState<Record<string, string>>({});
  const [rawName, setRawName] = useState("");
  const [canonName, setCanonName] = useState("");

  // Tokens state
  const [tokens, setTokens] = useState<
    {
      id: number;
      label: string | null;
      created_at: number;
      last_used_at: number | null;
    }[]
  >([]);
  const [tokenLabel, setTokenLabel] = useState("桌面端自动上传");
  const [mintedToken, setMintedToken] = useState<string | null>(null);

  // Admin RBAC, Member Profiles & Stopwords state
  const [members, setMembers] = useState<Record<string, unknown>[]>([]);
  const [functionsMap, setFunctionsMap] = useState<Record<string, string>>({});
  const [targetUser, setTargetUser] = useState("");
  const [selRoles, setSelRoles] = useState<string[]>([]);
  const [profPerson, setProfPerson] = useState("");
  const [profFn, setProfFn] = useState("");
  const [profTeam, setProfTeam] = useState("");
  const [csvInput, setCsvInput] = useState("");
  const [stopwords, setStopwords] = useState<
    { word: string; added_by: string }[]
  >([]);
  const [stopwordAdd, setStopwordAdd] = useState("");
  const [rebuildMsg, setRebuildMsg] = useState<string | null>(null);

  const loadAliases = (k = aliasKind) => {
    serverApi
      .getAliases(k)
      .then((res) => setAliases(res.aliases || {}))
      .catch(() => {});
  };

  const loadTokens = () => {
    serverApi
      .listTokens()
      .then((res) => setTokens(res.tokens || []))
      .catch(() => {});
  };

  const loadAdminData = () => {
    if (!isAdmin) return;
    serverApi
      .conceptsMembers()
      .then((res) => {
        setMembers(res.members || []);
        setFunctionsMap(res.functions || {});
      })
      .catch(() => {});
    serverApi
      .conceptsStopwords()
      .then((res) => setStopwords(res.words || []))
      .catch(() => {});
  };

  useEffect(() => {
    if (tab === "aliases") loadAliases();
    if (tab === "tokens") loadTokens();
    if (tab === "rbac") loadAdminData();
  }, [tab, aliasKind]);

  if (tab === "aliases") {
    return (
      <div className="card srv-stack">
        <div className="card-header">
          <h3 className="card-title">项目 / 模型 / 成员标准归并别名配置</h3>
          <select
            className="select"
            value={aliasKind}
            onChange={(e) =>
              setAliasKind(e.target.value as "project" | "model" | "person")
            }
          >
            <option value="project">项目名称归并</option>
            <option value="model">模型标识归并</option>
            <option value="person">成员姓名归并</option>
          </select>
        </div>

        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          <input
            className="input"
            style={{ minWidth: 230 }}
            placeholder="原始上报名称…"
            value={rawName}
            onChange={(e) => setRawName(e.target.value)}
          />
          <input
            className="input"
            style={{ minWidth: 230 }}
            placeholder="归并后标准名称…"
            value={canonName}
            onChange={(e) => setCanonName(e.target.value)}
          />
          <button
            type="button"
            className="btn btn-primary"
            disabled={!rawName.trim() || !canonName.trim()}
            onClick={async () => {
              try {
                await serverApi.setAlias(
                  aliasKind,
                  [rawName.trim()],
                  canonName.trim(),
                );
                setRawName("");
                setCanonName("");
                loadAliases();
              } catch (err) {
                notifyToast(errText(err), "warn");
              }
            }}
          >
            添加归并映射
          </button>
        </div>

        {Object.keys(aliases).length === 0 ? (
          <div style={{ fontSize: 12.5, color: "var(--fg-secondary)" }}>
            当前类别下尚未配置归并映射。
          </div>
        ) : (
          <table className="data-table">
            <thead>
              <tr>
                <th>原始上报值</th>
                <th>标准归并名称</th>
                <th>操作</th>
              </tr>
            </thead>
            <tbody>
              {Object.entries(aliases).map(([raw, canon]) => (
                <tr key={raw}>
                  <td className="tcer-mono">{raw}</td>
                  <td style={{ fontWeight: 600 }}>{canon}</td>
                  <td>
                    <button
                      type="button"
                      className="btn btn-xs btn-danger"
                      onClick={async () => {
                        try {
                          await serverApi.setAlias(aliasKind, [raw], null);
                          loadAliases();
                        } catch (err) {
                          notifyToast(errText(err), "warn");
                        }
                      }}
                    >
                      解除映射
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    );
  }

  if (tab === "tokens") {
    return (
      <div className="card srv-stack">
        <div className="card-header">
          <h3 className="card-title">桌面端长期上传令牌管理</h3>
          <span
            className="srv-info-hint"
            title="长期上传令牌仅能调用数据上传与只读查询接口，无法操作令牌列表或越权管理账号"
          >
            <Info size={11} />
            服务端仅存 SHA-256 哈希，最小权限隔离
          </span>
        </div>

        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          <input
            className="input"
            style={{ minWidth: 240 }}
            placeholder="令牌用途备注（如 办公工作站）…"
            value={tokenLabel}
            onChange={(e) => setTokenLabel(e.target.value)}
          />
          <button
            type="button"
            className="btn btn-primary"
            onClick={async () => {
              try {
                const res = await serverApi.createToken(tokenLabel);
                setMintedToken(res.token);
                loadTokens();
              } catch (err) {
                notifyToast(errText(err), "warn");
              }
            }}
          >
            签发新令牌
          </button>
        </div>

        {mintedToken && (
          <div className="srv-rail-card srv-rail-ok">
            <div style={{ fontWeight: 600 }}>
              请立即复制保存（明文仅展示这一次，服务端仅存储哈希指纹）：
            </div>
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 10,
                flexWrap: "wrap",
              }}
            >
              <code className="tcer-mono">{mintedToken}</code>
              <CopyButton text={mintedToken} label="复制令牌" />
            </div>
          </div>
        )}

        <table className="data-table">
          <thead>
            <tr>
              <th>令牌编号</th>
              <th>用途备注</th>
              <th>签发时间</th>
              <th>最近上传使用</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            {tokens.map((t) => (
              <tr key={t.id}>
                <td className="tcer-num tcer-mono">#{t.id}</td>
                <td>{t.label || "未命名令牌"}</td>
                <td className="tcer-num">{fmtEpochSec(t.created_at)}</td>
                <td className="tcer-num">
                  {t.last_used_at ? fmtEpochSec(t.last_used_at) : "尚未使用"}
                </td>
                <td>
                  <button
                    type="button"
                    className="btn btn-xs btn-danger"
                    onClick={async () => {
                      try {
                        await serverApi.deleteToken(t.id);
                        loadTokens();
                      } catch (err) {
                        notifyToast(errText(err), "warn");
                      }
                    }}
                  >
                    吊销
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    );
  }

  return (
    <div className="srv-stack">
      {/* Pipeline Full Rebuild & Role Assignment */}
      <div className="card srv-stack">
        <div className="card-header">
          <h3 className="card-title">站点角色权限与概念语料索引重算</h3>
          <button
            type="button"
            className="btn btn-orch"
            onClick={async () => {
              try {
                const res = await serverApi.conceptsPost("/rebuild", {
                  full: true,
                });
                const st = (res.stats as Record<string, unknown>) || {};
                setRebuildMsg(
                  `全量重算完成：处理授权会话 ${String(st.processed ?? 0)} 条（跳过未变 ${String(st.skipped ?? 0)} 条，清理撤回 ${String(st.purged ?? 0)} 条），词库版本 v${String(st.lexicon_version ?? 1)}，命中术语 ${String(st.usages ?? 0)} 次，检出误读 ${String(st.misreads ?? 0)} 次，候选新词 ${String(st.candidates ?? 0)} 个。`,
                );
                loadAdminData();
              } catch (err) {
                setRebuildMsg(errText(err));
              }
            }}
          >
            触发概念对齐全量重算
          </button>
        </div>

        {rebuildMsg && (
          <div className="srv-rail-card srv-rail-orch tcer-num">
            {rebuildMsg}
          </div>
        )}

        <div
          style={{
            display: "flex",
            gap: 12,
            alignItems: "center",
            flexWrap: "wrap",
          }}
        >
          <input
            className="input"
            style={{ minWidth: 190 }}
            placeholder="成员登录账号名…"
            value={targetUser}
            onChange={(e) => setTargetUser(e.target.value)}
          />
          {["concept_owner", "reviewer", "manager", "admin"].map((r) => (
            <label
              key={r}
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 5,
                cursor: "pointer",
                fontSize: 12.5,
              }}
            >
              <input
                type="checkbox"
                checked={selRoles.includes(r)}
                onChange={() =>
                  setSelRoles((prev) =>
                    prev.includes(r)
                      ? prev.filter((x) => x !== r)
                      : [...prev, r],
                  )
                }
              />
              {roleDisplay(r)}
            </label>
          ))}
          <button
            type="button"
            className="btn btn-primary"
            disabled={!targetUser.trim()}
            onClick={async () => {
              try {
                await serverApi.conceptsPost("/roles", {
                  username: targetUser.trim(),
                  roles: selRoles,
                });
                setTargetUser("");
                loadAdminData();
              } catch (err) {
                setRebuildMsg(errText(err));
              }
            }}
          >
            更新角色权限
          </button>
        </div>

        <div className="data-table-wrap">
          <table className="data-table">
            <thead>
              <tr>
                <th>成员 / 账号</th>
                <th>职能</th>
                <th>小组</th>
                <th>拥有角色</th>
                <th>快捷带入</th>
              </tr>
            </thead>
            <tbody>
              {members.map((m, idx) => {
                const uname = String(m.username ?? "");
                const person = String(m.person ?? m.display ?? uname);
                const uRoles = Array.isArray(m.roles)
                  ? (m.roles as string[])
                  : [];
                const fnKey = String(m.function ?? "");
                return (
                  <tr key={`${uname || person}-${idx}`}>
                    <td>
                      <div style={{ fontWeight: 600 }}>
                        {String(m.display ?? person)}
                      </div>
                      {uname && (
                        <div
                          className="tcer-mono"
                          style={{ fontSize: 11, color: "var(--fg-muted)" }}
                        >
                          {uname}
                        </div>
                      )}
                    </td>
                    <td>{functionsMap[fnKey] || fnKey || "-"}</td>
                    <td>{String(m.team || "-")}</td>
                    <td>
                      <div
                        style={{ display: "flex", gap: 6, flexWrap: "wrap" }}
                      >
                        {uRoles.length === 0 ? (
                          <span
                            style={{ fontSize: 11.5, color: "var(--fg-muted)" }}
                          >
                            普通成员
                          </span>
                        ) : (
                          uRoles.map((r) => (
                            <Badge key={r} tone="orch">
                              {roleDisplay(r)}
                            </Badge>
                          ))
                        )}
                      </div>
                    </td>
                    <td>
                      <div style={{ display: "flex", gap: 6 }}>
                        {uname && (
                          <button
                            type="button"
                            className="btn btn-xs"
                            onClick={() => {
                              setTargetUser(uname);
                              setSelRoles(uRoles);
                            }}
                          >
                            编辑角色
                          </button>
                        )}
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() => {
                            setProfPerson(person);
                            setProfFn(fnKey);
                            setProfTeam(String(m.team ?? ""));
                          }}
                        >
                          设置职能
                        </button>
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </div>

      {/* Member Function Assignment & Candidate Mining Stopwords */}
      <div className="srv-grid-2">
        <div className="card srv-stack">
          <div className="card-header">
            <h3 className="card-title">成员职能与小组档案维护（单条 / CSV 批导）</h3>
          </div>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <input
              className="input"
              placeholder="成员标识…"
              value={profPerson}
              onChange={(e) => setProfPerson(e.target.value)}
            />
            <select
              className="select"
              value={profFn}
              onChange={(e) => setProfFn(e.target.value)}
            >
              <option value="">选择职能…</option>
              {Object.entries(functionsMap).map(([k, lbl]) => (
                <option key={k} value={k}>
                  {lbl}
                </option>
              ))}
            </select>
            <input
              className="input"
              placeholder="所属小组…"
              value={profTeam}
              onChange={(e) => setProfTeam(e.target.value)}
            />
            <button
              type="button"
              className="btn btn-primary"
              disabled={!profPerson.trim()}
              onClick={async () => {
                try {
                  await serverApi.conceptsPost("/profiles/set", {
                    person: profPerson.trim(),
                    function: profFn,
                    team: profTeam.trim(),
                  });
                  setProfPerson("");
                  loadAdminData();
                } catch (err) {
                  notifyToast(errText(err), "warn");
                }
              }}
            >
              保存成员职能
            </button>
          </div>

          <textarea
            className="textarea"
            placeholder="CSV 批量导入格式：person,function,team,username（每行一人）…"
            value={csvInput}
            onChange={(e) => setCsvInput(e.target.value)}
          />
          <div>
            <button
              type="button"
              className="btn btn-sm"
              disabled={!csvInput.trim()}
              onClick={async () => {
                try {
                  const res = await serverApi.conceptsPost("/profiles/import", {
                    csv: csvInput,
                  });
                  setRebuildMsg(
                    `CSV 职能导入完成：已更新 ${String(res.imported ?? 0)} 人`,
                  );
                  setCsvInput("");
                  loadAdminData();
                } catch (err) {
                  notifyToast(errText(err), "warn");
                }
              }}
            >
              批量导入职能 CSV
            </button>
          </div>
        </div>

        <div className="card srv-stack">
          <div className="card-header">
            <h3 className="card-title">
              候选新词挖掘停用词表 ({stopwords.length})
            </h3>
          </div>
          <div style={{ display: "flex", gap: 8 }}>
            <input
              className="input"
              style={{ flex: 1 }}
              placeholder="输入需过滤的通用高频词（多个词用逗号或空格分隔）…"
              value={stopwordAdd}
              onChange={(e) => setStopwordAdd(e.target.value)}
            />
            <button
              type="button"
              className="btn btn-primary"
              disabled={!stopwordAdd.trim()}
              onClick={async () => {
                try {
                  await serverApi.conceptsPost("/stopwords", {
                    add: stopwordAdd.trim(),
                  });
                  setStopwordAdd("");
                  loadAdminData();
                } catch (err) {
                  notifyToast(errText(err), "warn");
                }
              }}
            >
              添加停用词
            </button>
          </div>

          <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
            {stopwords.length === 0 ? (
              <span style={{ fontSize: 12, color: "var(--fg-muted)" }}>
                当前仅启用内置通用工程停用词，暂无自定义停用词。
              </span>
            ) : (
              stopwords.map((sw) => (
                <span key={sw.word} className="badge badge-neutral">
                  {sw.word}
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{
                      border: "none",
                      color: "#fca5a5",
                      cursor: "pointer",
                      marginLeft: 4,
                      padding: 0,
                    }}
                    onClick={async () => {
                      try {
                        await serverApi.conceptsPost("/stopwords", {
                          remove: [sw.word],
                        });
                        loadAdminData();
                      } catch (err) {
                        notifyToast(errText(err), "warn");
                      }
                    }}
                  >
                    ×
                  </button>
                </span>
              ))
            )}
          </div>
        </div>
      </div>
    </div>
  );
}

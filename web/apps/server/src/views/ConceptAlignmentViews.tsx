import React, { useEffect, useState } from "react";
import {
  Badge,
  CodeBlock,
  CopyButton,
  Drawer,
  EmptyState,
  KpiCard,
  Modal,
} from "@tcer/ui";
import { serverApi } from "../api";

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
      return String(layer || "-");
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
      return "待评审";
    case "approved":
      return "已批准";
    case "rejected":
      return "已退回";
    default:
      return String(st || "-");
  }
}

function precisionText(p: unknown): string {
  switch (String(p || "")) {
    case "exact_turn":
      return "精确回合";
    case "exact_ts":
      return "精确时戳";
    case "block_share_est":
      return "区间分摊估算";
    default:
      return String(p || "-");
  }
}

function auditViewText(v: unknown): string {
  switch (String(v || "")) {
    case "personal_grantee":
      return "同伴授权查看";
    case "diagnosis":
      return "管理聚合诊断";
    case "personal_self":
      return "本人查阅";
    default:
      return String(v || "-");
  }
}

function verdictText(v: unknown): {
  label: string;
  tone: "success" | "danger" | "neutral";
} {
  switch (String(v || "")) {
    case "improved":
      return { label: "显著改善", tone: "success" };
    case "regressed":
      return { label: "回退恶化", tone: "danger" };
    case "unchanged":
      return { label: "无显著差异", tone: "neutral" };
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

/* ==========================================================================
   1. 我的概念 (Personal Concept Alignment & Privacy Controls — Redlines R1, R2, R4)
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
  const [fnVal, setFnVal] = useState("");
  const [teamVal, setTeamVal] = useState("");
  const [granteeInput, setGranteeInput] = useState("");
  const [msg, setMsg] = useState<string | null>(null);

  const load = (targetOwner = asOwner) => {
    serverApi
      .conceptsMe(targetOwner === username ? undefined : targetOwner)
      .then((res) => {
        setData(res);
        const prof = (res.profile as Record<string, unknown>) || {};
        setFnVal(String(prof.function ?? ""));
        setTeamVal(String(prof.team ?? ""));
      })
      .catch((err) => setMsg(String(err)));
  };

  useEffect(() => {
    load(asOwner);
  }, [asOwner]);

  if (!data) return <div className="card">正在加载个人概念对齐档案…</div>;

  const isGranteeView = Boolean(data.viewing_as_grantee);
  const consentOn = Boolean(
    (data.consent as Record<string, unknown>)?.consented_sessions ??
      data.consented,
  );
  const misreads = (data.ai_misreads as Record<string, unknown>[]) || [];
  const jargon = (data.private_jargon as Record<string, unknown>[]) || [];
  const fidelity = (data.fidelity as Record<string, unknown>) || {};
  const grants = (data.grants as string[]) || [];
  const accessLog = (data.access_log as Record<string, unknown>[]) || [];

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      {/* Privacy Redline Notice & Grantee Switcher */}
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
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <Badge tone="success">R2 个人隐私保护</Badge>
            <strong>个人概念视图仅您本人（或您显式授权的同伴）可见</strong>
          </div>
          <div style={{ fontSize: 12, color: "var(--fg-secondary)", marginTop: 4 }}>
            管理员与管理者均无特权直读个人视图；任何被授权访问或管理诊断查阅均写入下方 R4 审计日志。
          </div>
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
                查看已授权同伴：{g}
              </option>
            ))}
          </select>
        )}
      </div>

      {msg && <div className="card">{msg}</div>}

      {/* R1 Consent & Profile Editor */}
      {!isGranteeView && (
        <div className="card">
          <div className="card-header">
            <h3 className="card-title">职能档案与语义分析授权 (R1 红线)</h3>
            <div style={{ display: "flex", gap: 8 }}>
              <button
                type="button"
                className="btn btn-sm btn-primary"
                onClick={async () => {
                  await serverApi.conceptsPost("/consent", { on: true });
                  setMsg("已开启已上传会话的团队概念语义分析授权");
                  load();
                }}
              >
                开启语义授权
              </button>
              <button
                type="button"
                className="btn btn-sm btn-danger"
                onClick={async () => {
                  await serverApi.conceptsPost("/consent", { on: false });
                  setMsg("已撤回语义授权并级联清除全部衍生观测数据！");
                  load();
                }}
              >
                撤回授权并级联擦除数据
              </button>
            </div>
          </div>

          <div style={{ display: "flex", gap: 10, alignItems: "flex-end", flexWrap: "wrap" }}>
            <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span>我的职能角色</span>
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
              <span>所属小组 / 团队</span>
              <input
                className="input"
                value={teamVal}
                onChange={(e) => setTeamVal(e.target.value)}
              />
            </label>
            <button
              type="button"
              className="btn"
              onClick={async () => {
                await serverApi.conceptsPost("/my-profile", {
                  function: fnVal,
                  team: teamVal,
                });
                setMsg("个人职能档案已更新");
                load();
              }}
            >
              保存档案
            </button>
            <Badge tone={consentOn ? "success" : "neutral"}>
              当前语义授权：{consentOn ? "已授权活跃" : "未授权 / 已撤回"}
            </Badge>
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
          sub="概念丰富度越高代表领域表达越清晰"
        />
        <KpiCard
          label="AI 概念误读事件"
          value={String(misreads.length)}
          sub="检测到提问含概念后发生纠偏/返工"
        />
        <KpiCard
          label="子代理派发概念保真度"
          value={
            fidelity.ratio !== null && fidelity.ratio !== undefined
              ? `${(Number(fidelity.ratio) * 100).toFixed(1)}%`
              : "-"
          }
          sub={`派发 ${String(fidelity.dispatches ?? 0)} 次`}
        />
        <KpiCard
          label="个人高频新词候选"
          value={String(jargon.length)}
          sub="尚未收录进团队术语库的表达"
        />
      </div>

      {/* AI Misreads & Private Jargon */}
      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(380px, 1fr))",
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
            近期 AI 概念误读样本 ({misreads.length})
          </div>
          <table className="data-table">
            <thead>
              <tr>
                <th>概念</th>
                <th>项目</th>
                <th className="num">估算损耗</th>
                <th>计量精度</th>
              </tr>
            </thead>
            <tbody>
              {misreads.slice(0, 20).map((m, i) => (
                <tr key={i}>
                  <td style={{ fontWeight: 600 }}>
                    {String(m.label ?? m.slug ?? "-")}
                  </td>
                  <td>{String(m.project ?? "-")}</td>
                  <td className="num" style={{ color: "var(--metric-cost)" }}>
                    {m.cost_usd_est !== null && m.cost_usd_est !== undefined
                      ? `$${Number(m.cost_usd_est).toFixed(3)}`
                      : "-"}
                  </td>
                  <td>
                    <Badge tone="neutral">
                      {precisionText(m.cost_precision)}
                    </Badge>
                  </td>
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
            个人高频未收录词 ({jargon.length})
          </div>
          <table className="data-table">
            <thead>
              <tr>
                <th>词面</th>
                <th className="num">频次</th>
                <th>操作</th>
              </tr>
            </thead>
            <tbody>
              {jargon.slice(0, 20).map((j, i) => {
                const surf = String(j.surface ?? "");
                return (
                  <tr key={i}>
                    <td style={{ fontWeight: 600 }}>{surf}</td>
                    <td className="num">{String(j.count ?? j.freq ?? 0)}</td>
                    <td>
                      {!isGranteeView && (
                        <div style={{ display: "flex", gap: 6 }}>
                          <button
                            type="button"
                            className="btn btn-sm btn-primary"
                            onClick={async () => {
                              await serverApi.conceptsPost("/candidate", {
                                surface: surf,
                                action: "nominate",
                              });
                              load();
                            }}
                          >
                            提名为团队候选
                          </button>
                          <button
                            type="button"
                            className="btn btn-sm"
                            onClick={async () => {
                              await serverApi.conceptsPost("/candidate", {
                                surface: surf,
                                action: "ignore",
                              });
                              load();
                            }}
                          >
                            忽略
                          </button>
                        </div>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </div>

      {/* Personal View Grant & R4 Access Audit Log */}
      {!isGranteeView && (
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(360px, 1fr))",
            gap: 14,
          }}
        >
          <div className="card">
            <div className="card-header">
              <h3 className="card-title">个人视图同伴授权管理</h3>
            </div>
            <div style={{ display: "flex", gap: 8, marginBottom: 10 }}>
              <input
                className="input"
                placeholder="输入被授权同事账号名…"
                value={granteeInput}
                onChange={(e) => setGranteeInput(e.target.value)}
              />
              <button
                type="button"
                className="btn btn-primary"
                disabled={!granteeInput.trim()}
                onClick={async () => {
                  await serverApi.conceptsPost("/grant", {
                    grantee: granteeInput.trim(),
                  });
                  setGranteeInput("");
                  load();
                }}
              >
                授予查看权
              </button>
            </div>
            <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
              {grants.map((g) => (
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
                    }}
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
              ))}
            </div>
          </div>

          <div className="data-table-wrap">
            <div
              style={{
                padding: "10px 14px",
                fontWeight: 600,
                borderBottom: "1px solid var(--border-subtle)",
              }}
            >
              R4 访问审计透明日志 ({accessLog.length})
            </div>
            <table className="data-table">
              <thead>
                <tr>
                  <th>时间</th>
                  <th>访问者</th>
                  <th>视图类型</th>
                </tr>
              </thead>
              <tbody>
                {accessLog.map((l, idx) => (
                  <tr key={idx}>
                    <td className="tcer-num" style={{ fontSize: 11.5 }}>
                      {l.ts
                        ? new Date(Number(l.ts) * 1000).toLocaleString("zh-CN")
                        : "-"}
                    </td>
                    <td>{String(l.viewer ?? "-")}</td>
                    <td>{auditViewText(l.view)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}
    </div>
  );
}

/* ==========================================================================
   2. 团队概念 (Organization Concept Directory, Co-occurrence & Context Pack)
   ========================================================================== */

export function ConceptsOrgView({ canReview }: { canReview: boolean }) {
  const [data, setData] = useState<Record<string, unknown> | null>(null);
  const [detail, setDetail] = useState<Record<string, unknown> | null>(null);
  const [ctxProject, setCtxProject] = useState("");
  const [ctxMode, setCtxMode] = useState("compact");
  const [ctxPack, setCtxPack] = useState<string | null>(null);
  const [ctxSlugs, setCtxSlugs] = useState<string[]>([]);
  const [msg, setMsg] = useState<string | null>(null);

  const load = () => {
    serverApi.conceptsOrg().then(setData).catch(() => {});
  };

  useEffect(() => {
    load();
  }, []);

  if (!data) return <div className="card">正在加载团队概念图谱…</div>;

  const concepts = (data.concepts as Record<string, unknown>[]) || [];
  const projects = (data.projects as string[]) || [];
  const cooccRaw = data.cooccurrence as
    | Record<string, unknown>[]
    | { edges?: Record<string, unknown>[] }
    | null;
  const coocc: Record<string, unknown>[] = Array.isArray(cooccRaw)
    ? cooccRaw
    : cooccRaw?.edges || [];
  const candidates = (data.candidates as Record<string, unknown>[]) || [];

  const detailConcept =
    (detail?.concept as Record<string, unknown> | undefined) ?? detail;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      {/* Context Pack Generator + T0 Intervention Recorder */}
      <div className="card">
        <div className="card-header">
          <h3 className="card-title">
            项目级规则文件（CLAUDE.md / AGENTS.md）概念上下文包生成与介入点登记
          </h3>
        </div>
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
          <select
            className="select"
            value={ctxProject}
            onChange={(e) => setCtxProject(e.target.value)}
          >
            <option value="">全部项目通用术语包</option>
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
            <option value="compact">紧凑定义模式</option>
            <option value="full">完整含误读反例模式</option>
          </select>
          <button
            type="button"
            className="btn btn-primary"
            onClick={async () => {
              const res = await serverApi.conceptsContext(ctxProject, ctxMode);
              setCtxPack(String(res.markdown ?? ""));
              setCtxSlugs((res.slugs as string[]) || []);
            }}
          >
            生成上下文片段
          </button>
          {ctxPack && ctxProject && (
            <button
              type="button"
              className="btn btn-orch"
              onClick={async () => {
                await serverApi.conceptsPost("/context/intervene", {
                  project: ctxProject,
                  slugs: ctxSlugs,
                  mode: ctxMode,
                  note: "写入项目 CLAUDE.md / AGENTS.md",
                });
                setMsg(
                  `已记录项目「${ctxProject}」上下文介入时间锚点 T0，后续可在「概念诊断」观察前后改善效果！`,
                );
              }}
            >
              登记已写入项目规则 (T0 锚点)
            </button>
          )}
        </div>
        {msg && (
          <div style={{ marginTop: 8, fontSize: 12, color: "#86efac" }}>
            {msg}
          </div>
        )}
        {ctxPack && (
          <div style={{ marginTop: 10 }}>
            <CodeBlock
              title="可粘贴进项目 CLAUDE.md / AGENTS.md 的权威术语块"
              code={ctxPack}
              maxHeight={220}
            />
          </div>
        )}
      </div>

      {/* Active Team Concepts Table */}
      <div className="data-table-wrap">
        <div
          style={{
            padding: "10px 14px",
            fontWeight: 600,
            borderBottom: "1px solid var(--border-subtle)",
          }}
        >
          团队权威概念目录 ({concepts.length})
        </div>
        {concepts.length === 0 ? (
          <div style={{ padding: 24 }}>
            <EmptyState title="尚未录入或导入团队概念词条" />
          </div>
        ) : (
          <table className="data-table">
            <thead>
              <tr>
                <th>概念标识</th>
                <th>标准术语</th>
                <th>架构层级</th>
                <th>状态</th>
                <th>权威定义</th>
                <th className="num">误读率 (≥3人披露)</th>
                <th>操作</th>
              </tr>
            </thead>
            <tbody>
              {concepts.map((c) => {
                const slug = String(c.slug ?? "");
                return (
                  <tr key={slug}>
                    <td className="tcer-mono">{slug}</td>
                    <td style={{ fontWeight: 600 }}>
                      {String(c.pref_label ?? c.label ?? slug)}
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
                    <td className="num">
                      {c.misread_rate !== null && c.misread_rate !== undefined
                        ? `${(Number(c.misread_rate) * 100).toFixed(1)}%`
                        : "隐私隐藏 (<3人)"}
                    </td>
                    <td>
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={async () => {
                          const d = await serverApi.conceptDetail(slug);
                          setDetail(d);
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

      {/* Co-occurrence & Public Candidate Queue */}
      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(380px, 1fr))",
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
            概念共现网络（归一化互信息关联度）
          </div>
          {coocc.length === 0 ? (
            <div style={{ padding: 16, color: "var(--fg-secondary)", fontSize: 12.5 }}>
              当前共现样本积累中（满足最小共现频次与人数门槛后展示）。
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>概念 A</th>
                  <th>概念 B</th>
                  <th className="num">共现会话</th>
                  <th className="num">关联度</th>
                </tr>
              </thead>
              <tbody>
                {coocc.slice(0, 15).map((e, idx) => (
                  <tr key={idx}>
                    <td style={{ fontWeight: 600 }}>{String(e.a_label ?? e.a ?? "")}</td>
                    <td style={{ fontWeight: 600 }}>{String(e.b_label ?? e.b ?? "")}</td>
                    <td className="num">{String(e.sessions ?? e.count ?? 0)}</td>
                    <td className="num">{Number(e.npmi ?? 0).toFixed(2)}</td>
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
            跨成员高频新词候选（按似然比显著度排序，至少 3 人使用才展示）
          </div>
          {candidates.length === 0 ? (
            <div style={{ padding: 16, color: "var(--fg-secondary)", fontSize: 12.5 }}>
              暂无待提名的跨成员高频新词候选。
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>候选词面</th>
                  <th className="num">使用人数</th>
                  <th className="num">显著度</th>
                  <th>操作</th>
                </tr>
              </thead>
              <tbody>
                {candidates.slice(0, 15).map((cand, idx) => {
                  const surf = String(cand.surface ?? "");
                  return (
                    <tr key={idx}>
                      <td style={{ fontWeight: 600 }}>{surf}</td>
                      <td className="num">
                        {String(cand.n_persons ?? cand.persons ?? 0)}
                      </td>
                      <td className="num">{Number(cand.g2 ?? 0).toFixed(1)}</td>
                      <td>
                        <div style={{ display: "flex", gap: 6 }}>
                          <button
                            type="button"
                            className="btn btn-sm btn-primary"
                            onClick={async () => {
                              await serverApi.conceptsPost("/candidate", {
                                surface: surf,
                                action: "nominate",
                              });
                              load();
                            }}
                          >
                            提名
                          </button>
                          {canReview && (
                            <button
                              type="button"
                              className="btn btn-sm btn-danger"
                              onClick={async () => {
                                await serverApi.conceptsPost("/candidate", {
                                  surface: surf,
                                  action: "reject",
                                });
                                load();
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

      <Drawer
        open={detail !== null}
        title={`概念详情：${String(
          detailConcept?.pref_label ??
            detailConcept?.label ??
            detailConcept?.slug ??
            "",
        )}`}
        onClose={() => setDetail(null)}
      >
        {detail && detailConcept && (
          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div className="card">
              <div style={{ display: "flex", alignItems: "center", gap: 8, marginBottom: 8 }}>
                <Badge tone="orch">{String(detailConcept.slug ?? "")}</Badge>
                <Badge tone="neutral">{mdaLabel(detailConcept.mda_layer)}</Badge>
                <Badge tone="success">{statusText(detailConcept.status ?? "active")}</Badge>
              </div>
              <div style={{ fontSize: 13.5, lineHeight: 1.6 }}>
                {String(detailConcept.definition ?? "暂无定义")}
              </div>
              {Array.isArray(detailConcept.alt_labels) &&
                detailConcept.alt_labels.length > 0 && (
                  <div style={{ marginTop: 8, fontSize: 12, color: "var(--fg-secondary)" }}>
                    常见别名：{(detailConcept.alt_labels as string[]).join("、")}
                  </div>
                )}
            </div>

            {Array.isArray(detailConcept.misconceptions) &&
              detailConcept.misconceptions.length > 0 && (
                <div className="card">
                  <div style={{ fontWeight: 600, marginBottom: 6 }}>
                    常见误读与反例边界
                  </div>
                  {(detailConcept.misconceptions as Record<string, unknown>[]).map(
                    (m, i) => (
                      <div key={i} style={{ fontSize: 12.5, marginBottom: 6 }}>
                        <div style={{ color: "#fca5a5" }}>
                          ✕ 误解：{String(m.wrong ?? "")}
                        </div>
                        <div style={{ color: "#86efac" }}>
                          ✓ 正解：{String(m.right ?? "")}
                        </div>
                      </div>
                    ),
                  )}
                </div>
              )}

            <CodeBlock
              title="完整概念元数据与脱敏语料证据"
              code={JSON.stringify(detail, null, 2)}
              maxHeight={360}
            />
          </div>
        )}
      </Drawer>
    </div>
  );
}

/* ==========================================================================
   3. 概念诊断 (Manager Concept Misread Cost & Intervention Evaluation — R3 ≥5)
   ========================================================================== */

export function ConceptsDiagView() {
  const [data, setData] = useState<Record<string, unknown> | null>(null);
  const [interventions, setInterventions] = useState<Record<string, unknown>[]>(
    [],
  );
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    serverApi
      .conceptsDiagnosis()
      .then(setData)
      .catch((err) => setError(String(err)));
    serverApi
      .conceptsInterventions()
      .then((res) => setInterventions(res.effects || []))
      .catch(() => {});
  }, []);

  if (error) {
    return <EmptyState title="无法访问概念管理诊断" description={error} />;
  }
  if (!data) return <div className="card">正在计算团队概念损耗与干预效果…</div>;

  if (data.insufficient) {
    return (
      <EmptyState
        title="R3 最小聚合人数保护生效中"
        description={String(data.reason ?? "已授权成员不足 5 人，暂不输出管理诊断")}
      />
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
  const cov = (data.coverage as Record<string, unknown>) || {};

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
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
        <Badge tone="orch">
          R3 聚合披露门禁：所有切片均满足 ≥ 5 名成员且绝不含个人排行
        </Badge>
        <span
          className="tcer-num"
          style={{
            fontSize: 12,
            color: "var(--fg-secondary)",
            display: "inline-flex",
            gap: 14,
          }}
        >
          <span>已授权分析成员 {String(cov.analysed_persons ?? 0)} 人</span>
          <span>授权会话 {String(cov.consented ?? 0)} 条</span>
        </span>
      </div>

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(400px, 1fr))",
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
            高误读成本概念排行 ({byConcept.length})
          </div>
          {byConcept.length === 0 ? (
            <div style={{ padding: 18, color: "var(--fg-secondary)", fontSize: 12.5 }}>
              当前暂无触发 ≥5 人同时误读的高损耗概念。
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>概念</th>
                  <th className="num">涉及人数</th>
                  <th className="num">误读次数</th>
                  <th className="num">误读率</th>
                  <th className="num">估算浪费成本</th>
                </tr>
              </thead>
              <tbody>
                {byConcept.map((c, i) => {
                  const sup = Boolean(c.suppressed);
                  return (
                    <tr key={i}>
                      <td style={{ fontWeight: 600 }}>
                        {String(c.label ?? c.key ?? "-")}
                      </td>
                      {sup ? (
                        <td colSpan={4} className="num">
                          <Badge tone="neutral">R3 隐私隐藏 (&lt;5人)</Badge>
                        </td>
                      ) : (
                        <>
                          <td className="num">{String(c.n_persons ?? 0)}</td>
                          <td className="num">{String(c.events ?? 0)}</td>
                          <td className="num">
                            {c.rate !== null && c.rate !== undefined
                              ? `${(Number(c.rate) * 100).toFixed(1)}%`
                              : "-"}
                          </td>
                          <td className="num" style={{ color: "var(--metric-cost)" }}>
                            {c.cost_usd_est !== null && c.cost_usd_est !== undefined
                              ? `$${Number(c.cost_usd_est).toFixed(2)}`
                              : "-"}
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
          <div
            style={{
              padding: "10px 14px",
              fontWeight: 600,
              borderBottom: "1px solid var(--border-subtle)",
            }}
          >
            项目级概念误读损耗分布 ({byProject.length})
          </div>
          {byProject.length === 0 ? (
            <div style={{ padding: 18, color: "var(--fg-secondary)", fontSize: 12.5 }}>
              当前暂无满足 ≥5 人聚合披露门槛的项目误读切片。
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>项目</th>
                  <th className="num">涉及人数</th>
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
                      <td style={{ fontWeight: 600 }}>{String(p.label ?? "-")}</td>
                      {sup ? (
                        <td colSpan={4} className="num">
                          <Badge tone="neutral">R3 隐私隐藏 (&lt;5人)</Badge>
                        </td>
                      ) : (
                        <>
                          <td className="num">{String(p.n_persons ?? 0)}</td>
                          <td className="num">{String(p.events ?? 0)}</td>
                          <td style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                            {Array.isArray(p.top_concepts)
                              ? (p.top_concepts as string[]).join("、")
                              : "-"}
                          </td>
                          <td className="num" style={{ color: "var(--metric-cost)" }}>
                            {p.cost_usd_est !== null && p.cost_usd_est !== undefined
                              ? `$${Number(p.cost_usd_est).toFixed(2)}`
                              : "-"}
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

      {interventions.length > 0 && (
        <div className="data-table-wrap">
          <div
            style={{
              padding: "10px 14px",
              fontWeight: 600,
              borderBottom: "1px solid var(--border-subtle)",
            }}
          >
            项目规则文件介入前后重采样效果评估
          </div>
          <table className="data-table">
            <thead>
              <tr>
                <th>项目</th>
                <th className="num">介入前误读率</th>
                <th className="num">介入后误读率</th>
                <th>统计裁决</th>
              </tr>
            </thead>
            <tbody>
              {interventions.map((iv, idx) => {
                const vd = verdictText(iv.verdict);
                return (
                  <tr key={idx}>
                    <td style={{ fontWeight: 600 }}>
                      {String(iv.project ?? "-")}
                    </td>
                    <td className="num">
                      {iv.before_rate !== null && iv.before_rate !== undefined
                        ? `${(Number(iv.before_rate) * 100).toFixed(1)}%`
                        : "-"}
                    </td>
                    <td className="num">
                      {iv.after_rate !== null && iv.after_rate !== undefined
                        ? `${(Number(iv.after_rate) * 100).toFixed(1)}%`
                        : "-"}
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
    </div>
  );
}

/* ==========================================================================
   4. 概念治理 (Proposals, Disputes, Termbase Import/Export & Source Documents)
   ========================================================================== */

export function ConceptsAdminView({ isAdmin }: { isAdmin: boolean }) {
  const [proposals, setProposals] = useState<Record<string, unknown>[]>([]);
  const [canReview, setCanReview] = useState(false);
  const [docs, setDocs] = useState<Record<string, unknown>[]>([]);
  const [docKinds, setDocKinds] = useState<Record<string, string>>({});

  // Propose modal
  const [propOpen, setPropOpen] = useState(false);
  const [slug, setSlug] = useState("");
  const [prefLabel, setPrefLabel] = useState("");
  const [definition, setDefinition] = useState("");
  const [reason, setReason] = useState("");

  // Import JSON
  const [importJson, setImportJson] = useState("");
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
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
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
          <strong>团队概念变更提案与文档语料治理</strong>
          <div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
            支持成员发起词条新增/修订提案、评审员审批、桌面端术语库双向同步与技术文档语料摄取。
          </div>
        </div>
        <div style={{ display: "flex", gap: 8 }}>
          <button
            type="button"
            className="btn"
            onClick={async () => {
              const tb = await serverApi.conceptsExportTermbase(true);
              const blob = new Blob([JSON.stringify(tb, null, 2)], {
                type: "application/json",
              });
              const url = URL.createObjectURL(blob);
              const a = document.createElement("a");
              a.href = url;
              a.download = "team-termbase.json";
              a.click();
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

      {statusMsg && <div className="card">{statusMsg}</div>}

      {/* Proposals Queue */}
      <div className="data-table-wrap">
        <div
          style={{
            padding: "10px 14px",
            fontWeight: 600,
            borderBottom: "1px solid var(--border-subtle)",
          }}
        >
          概念变更提案队列 ({proposals.length})
        </div>
        <table className="data-table">
          <thead>
            <tr>
              <th>编号</th>
              <th>概念标识</th>
              <th>动作</th>
              <th>提案人</th>
              <th>提案理由</th>
              <th>状态</th>
              <th>评审操作</th>
            </tr>
          </thead>
          <tbody>
            {proposals.map((p) => {
              const pid = Number(p.id);
              const st = String(p.status ?? "open");
              const act = String(p.action ?? "");
              return (
                <tr key={pid}>
                  <td className="tcer-num">#{pid}</td>
                  <td className="tcer-mono">{String(p.slug ?? "")}</td>
                  <td>
                    {act === "deprecate"
                      ? "废弃词条"
                      : act === "add"
                        ? "新增词条"
                        : "新增 / 修订"}
                  </td>
                  <td>{String(p.author ?? "")}</td>
                  <td>{String(p.reason ?? "")}</td>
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
                    {canReview && st === "open" && (
                      <div style={{ display: "flex", gap: 6 }}>
                        <button
                          type="button"
                          className="btn btn-sm btn-primary"
                          onClick={async () => {
                            await serverApi.conceptsPost("/decide", {
                              id: pid,
                              approve: true,
                              note: "审核通过",
                            });
                            load();
                          }}
                        >
                          批准生效
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm btn-danger"
                          onClick={async () => {
                            await serverApi.conceptsPost("/decide", {
                              id: pid,
                              approve: false,
                              note: "需补充定义边界",
                            });
                            load();
                          }}
                        >
                          退回
                        </button>
                      </div>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>

      {/* Termbase JSON Import & Document Upload */}
      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(380px, 1fr))",
          gap: 14,
        }}
      >
        <div className="card">
          <div className="card-header">
            <h3 className="card-title">导入桌面端术语库文件</h3>
          </div>
          <textarea
            className="textarea"
            style={{ width: "100%", marginBottom: 8 }}
            placeholder='粘贴 termbase.json 内容 ({"terms": [...]})…'
            value={importJson}
            onChange={(e) => setImportJson(e.target.value)}
          />
          <div style={{ display: "flex", gap: 8 }}>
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
                  setStatusMsg(`预校验通过：${JSON.stringify(res)}`);
                } catch (err) {
                  setStatusMsg(`导入预览失败：${String(err)}`);
                }
              }}
            >
              预校验差异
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
                  setStatusMsg(`导入完成：${JSON.stringify(res)}`);
                  load();
                } catch (err) {
                  setStatusMsg(`导入失败：${String(err)}`);
                }
              }}
            >
              {isAdmin ? "管理员直接生效导入" : "转为变更提案导入"}
            </button>
          </div>
        </div>

        <div className="card">
          <div className="card-header">
            <h3 className="card-title">上传团队基准文档（设计文档 / 架构说明 / 术语表）</h3>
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
            placeholder="粘贴文档正文（服务端自动执行隐私信息脱敏并参与概念共现挖掘）…"
            value={docText}
            onChange={(e) => setDocText(e.target.value)}
          />
          <button
            type="button"
            className="btn btn-primary"
            disabled={!docTitle.trim() || !docText.trim()}
            onClick={async () => {
              await serverApi.conceptsPost("/documents", {
                kind: docKind,
                title: docTitle,
                text: docText,
                visibility: "public",
              });
              setDocTitle("");
              setDocText("");
              load();
            }}
          >
            上传文档（已收录 {docs.length} 份）
          </button>
        </div>
      </div>

      <Modal
        open={propOpen}
        title="发起新概念或修订提案"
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
                  await serverApi.conceptsPost("/propose", {
                    entry: {
                      slug,
                      pref_label: prefLabel,
                      definition,
                      status: "active",
                      mda_layer: "mechanics",
                    },
                    reason,
                  });
                  setPropOpen(false);
                  load();
                } catch (err) {
                  setStatusMsg(String(err));
                }
              }}
            >
              提交提案
            </button>
          </>
        }
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <input
            className="input"
            placeholder="概念标识（例如 context-compaction）"
            value={slug}
            onChange={(e) => setSlug(e.target.value)}
          />
          <input
            className="input"
            placeholder="标准中文名称（例如 上下文压缩）"
            value={prefLabel}
            onChange={(e) => setPrefLabel(e.target.value)}
          />
          <textarea
            className="textarea"
            placeholder="权威定义说明…"
            value={definition}
            onChange={(e) => setDefinition(e.target.value)}
          />
          <input
            className="input"
            placeholder="提案背景或理由…"
            value={reason}
            onChange={(e) => setReason(e.target.value)}
          />
        </div>
      </Modal>
    </div>
  );
}

/* ==========================================================================
   5. 系统管理视图：聚合别名 (Aliases) / 成员权限 (RBAC) / Auth Token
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
      label: string;
      prefix: string;
      created_at: number;
      last_used_at: number | null;
    }[]
  >([]);
  const [tokenLabel, setTokenLabel] = useState("桌面端自动上传");
  const [mintedToken, setMintedToken] = useState<string | null>(null);

  // Admin RBAC & pipeline state
  const [roleUsers, setRoleUsers] = useState<
    { username: string; roles: string[] }[]
  >([]);
  const [targetUser, setTargetUser] = useState("");
  const [selRoles, setSelRoles] = useState<string[]>([]);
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

  const loadRoles = () => {
    if (!isAdmin) return;
    serverApi
      .conceptsRoles()
      .then((res) => setRoleUsers(res.users || []))
      .catch(() => {});
  };

  useEffect(() => {
    if (tab === "aliases") loadAliases();
    if (tab === "tokens") loadTokens();
    if (tab === "rbac") loadRoles();
  }, [tab, aliasKind]);

  if (tab === "aliases") {
    return (
      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 14 }}>
        <div className="card-header">
          <h3 className="card-title">项目 / 模型 / 成员归并别名配置</h3>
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
              await serverApi.setAlias(
                aliasKind,
                [rawName.trim()],
                canonName.trim(),
              );
              setRawName("");
              setCanonName("");
              loadAliases();
            }}
          >
            添加归并映射
          </button>
        </div>

        <table className="data-table">
          <thead>
            <tr>
              <th>原始值</th>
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
                    className="btn btn-sm btn-danger"
                    onClick={async () => {
                      await serverApi.setAlias(aliasKind, [raw], null);
                      loadAliases();
                    }}
                  >
                    解除
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    );
  }

  if (tab === "tokens") {
    return (
      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 14 }}>
        <div className="card-header">
          <h3 className="card-title">桌面端长期上传令牌管理</h3>
        </div>
        <div style={{ display: "flex", gap: 8 }}>
          <input
            className="input"
            style={{ minWidth: 240 }}
            placeholder="令牌备注用途…"
            value={tokenLabel}
            onChange={(e) => setTokenLabel(e.target.value)}
          />
          <button
            type="button"
            className="btn btn-primary"
            onClick={async () => {
              const res = await serverApi.createToken(tokenLabel);
              setMintedToken(res.token);
              loadTokens();
            }}
          >
            签发新令牌
          </button>
        </div>

        {mintedToken && (
          <div
            className="card"
            style={{
              borderColor: "rgba(34, 197, 94, 0.45)",
              background: "rgba(34, 197, 94, 0.09)",
            }}
          >
            <div style={{ fontWeight: 600, marginBottom: 6 }}>
              请立即复制保存（明文仅展示这一次，服务端仅存储哈希指纹）：
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
              <code className="tcer-mono">{mintedToken}</code>
              <CopyButton text={mintedToken} label="复制令牌" />
            </div>
          </div>
        )}

        <table className="data-table">
          <thead>
            <tr>
              <th>令牌前缀</th>
              <th>用途备注</th>
              <th>签发时间</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            {tokens.map((t) => (
              <tr key={t.id}>
                <td className="tcer-mono">{t.prefix}…</td>
                <td>{t.label}</td>
                <td className="tcer-num">
                  {new Date(t.created_at * 1000).toLocaleString("zh-CN")}
                </td>
                <td>
                  <button
                    type="button"
                    className="btn btn-sm btn-danger"
                    onClick={async () => {
                      await serverApi.deleteToken(t.id);
                      loadTokens();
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
    <div className="card" style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      <div className="card-header">
        <h3 className="card-title">站点角色权限与概念索引全量重算</h3>
        <button
          type="button"
          className="btn btn-orch"
          onClick={async () => {
            const res = await serverApi.conceptsPost("/rebuild", {
              full: true,
            });
            const st = (res.stats as Record<string, unknown>) || {};
            setRebuildMsg(
              `全量重算完成：已处理授权会话 ${String(st.sessions_scanned ?? 0)} 条，提取词库版本 v${String(st.termbase_version ?? 0)}，挖掘候选新词 ${String(st.candidates ?? 0)} 个。`,
            );
          }}
        >
          触发概念对齐全量重算
        </button>
      </div>

      {rebuildMsg && (
        <div
          className="card"
          style={{
            borderColor: "rgba(6, 182, 212, 0.35)",
            background: "rgba(6, 182, 212, 0.08)",
            fontSize: 12.5,
          }}
        >
          {rebuildMsg}
        </div>
      )}

      <div style={{ display: "flex", gap: 12, alignItems: "center", flexWrap: "wrap" }}>
        <input
          className="input"
          style={{ minWidth: 190 }}
          placeholder="成员账号名…"
          value={targetUser}
          onChange={(e) => setTargetUser(e.target.value)}
        />
        {["reviewer", "manager", "admin"].map((r) => (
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
            await serverApi.conceptsPost("/roles", {
              username: targetUser.trim(),
              roles: selRoles,
            });
            setTargetUser("");
            loadRoles();
          }}
        >
          更新角色权限
        </button>
      </div>

      <table className="data-table">
        <thead>
          <tr>
            <th>账号</th>
            <th>拥有角色</th>
          </tr>
        </thead>
        <tbody>
          {roleUsers.map((u) => (
            <tr key={u.username}>
              <td className="tcer-mono">{u.username}</td>
              <td>
                <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                  {u.roles.map((r) => (
                    <Badge key={r} tone="orch">
                      {roleDisplay(r)}
                    </Badge>
                  ))}
                </div>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

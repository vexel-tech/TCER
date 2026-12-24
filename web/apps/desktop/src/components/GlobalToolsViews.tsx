import React, { useEffect, useMemo, useState } from "react";
import {
  Badge,
  CodeBlock,
  CopyButton,
  EmptyState,
  KpiCard,
  MarkdownBlock,
  Modal,
  SourceBadge,
  type Artifact,
  type ProjectRef,
  type TermEntry,
  type TermHit,
} from "@tcer/ui";
import {
  desktopApi,
  triggerBrowserDownload,
  type DeleteOutcomeDto,
  type DeletePreviewDto,
  type HiddenEntry,
  type SessionIdentity,
  type StoredUploadConfig,
  type TermbaseBundleDto,
  type UpdateCheckDto,
  type UploadPreviewDto,
  type WeeklyBundleDto,
} from "../ipc";
import { OutboundConfirmModal } from "./InsightsAndSemantics";

/* ==========================================================================
   1. Termbase Workbench (术语库工作台)
   ========================================================================== */

const EMPTY_TERM: TermEntry = {
  slug: "",
  pref_label: "",
  term_en: "",
  alt_labels: [],
  status: "active",
  mda_layer: "mechanics",
  definition: "",
  renderings: {},
  misconceptions: [],
  notes: "",
  owner: "",
};

function mdaLayerLabel(layer: string): string {
  switch (layer) {
    case "mechanics":
      return "机制层";
    case "dynamics":
      return "动态层";
    case "aesthetics":
      return "体验层";
    case "cross":
      return "跨层";
    default:
      return layer || "未分类";
  }
}

function termStatusLabel(status: string): string {
  switch (status) {
    case "active":
      return "生效";
    case "draft":
      return "草稿";
    case "deprecated":
      return "已废弃";
    default:
      return status;
  }
}

function deleteModeLabel(mode: string): string {
  switch (mode) {
    case "official":
      return "官方命令";
    case "physical":
      return "直接清理";
    case "hidden":
      return "本地隐藏";
    case "unsupported":
      return "保留不删";
    default:
      return mode;
  }
}

export function TermbaseView() {
  const [bundle, setBundle] = useState<TermbaseBundleDto | null>(null);
  const [editing, setEditing] = useState<TermEntry | null>(null);
  const [origSlug, setOrigSlug] = useState<string | null>(null);
  const [aliasesText, setAliasesText] = useState("");
  const [scanInput, setScanInput] = useState("");
  const [scanHits, setScanHits] = useState<TermHit[]>([]);
  const [scanDone, setScanDone] = useState(false);
  const [outboundTask, setOutboundTask] = useState<
    "ambiguity" | "lookup" | null
  >(null);
  const [outboundReport, setOutboundReport] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = () => {
    desktopApi
      .loadTermbase()
      .then((res) => setBundle(res))
      .catch((err) => setError(String(err)));
  };

  useEffect(() => {
    load();
  }, []);

  const openEditor = (entry?: TermEntry) => {
    const target = entry ? { ...entry } : { ...EMPTY_TERM };
    setEditing(target);
    setOrigSlug(entry ? entry.slug : null);
    setAliasesText((target.alt_labels || []).join(", "));
    setError(null);
  };

  const handleSaveEntry = async () => {
    if (!editing) return;
    setError(null);
    const next: TermEntry = {
      ...editing,
      alt_labels: aliasesText
        .split(/[,，]/)
        .map((s) => s.trim())
        .filter(Boolean),
    };
    try {
      const updated = await desktopApi.saveTermbaseEntry(next, origSlug);
      setBundle(updated);
      setEditing(null);
    } catch (err) {
      setError(String(err));
    }
  };

  const handleOfflineScan = async () => {
    setError(null);
    try {
      const hits = await desktopApi.scanTextTerms(scanInput, false);
      setScanHits(hits);
      setScanDone(true);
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
          <h2 style={{ margin: 0, fontSize: 16 }}>术语库管理</h2>
          <div
            style={{
              fontSize: 12,
              color: "var(--fg-secondary)",
              marginTop: 3,
              display: "flex",
              gap: 14,
              flexWrap: "wrap",
            }}
          >
            <span>
              本地文件：<span className="tcer-mono">{bundle?.path || "-"}</span>
            </span>
            <span>共 {bundle?.termbase.terms.length ?? 0} 个词条</span>
          </div>
        </div>
        <div style={{ display: "flex", gap: 8 }}>
          <button
            type="button"
            className="btn"
            onClick={async () => {
              const res = await desktopApi.exportTermbaseMarkdown();
              triggerBrowserDownload(res.filename, res.mime_type, res.content);
            }}
          >
            导出 Markdown 术语表
          </button>
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => openEditor()}
          >
            + 新建术语词条
          </button>
        </div>
      </div>

      {error && (
        <div
          className="card"
          style={{ borderColor: "rgba(239,68,68,0.45)", color: "#fca5a5" }}
        >
          {error}
        </div>
      )}

      {/* Offline Term Scanner & Opt-in Jev Ambiguity / Reverse Lookup */}
      <div className="card">
        <div className="card-header">
          <h3 className="card-title">文本术语检测与反向查词</h3>
        </div>
        <textarea
          className="textarea"
          style={{ width: "100%", marginBottom: 8 }}
          placeholder="粘贴需求描述、提问内容或文档片段，检测已有术语、潜在歧义或按语义反向查词…"
          value={scanInput}
          onChange={(e) => {
            setScanInput(e.target.value);
            setScanDone(false);
          }}
        />
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          <button
            type="button"
            className="btn btn-primary"
            disabled={!scanInput.trim()}
            onClick={handleOfflineScan}
          >
            本地术语扫描
          </button>
          <button
            type="button"
            className="btn btn-orch"
            disabled={!scanInput.trim()}
            onClick={() => setOutboundTask("ambiguity")}
          >
            Jev 术语歧义扫描（需确认外发）
          </button>
          <button
            type="button"
            className="btn btn-orch"
            disabled={!scanInput.trim()}
            onClick={() => setOutboundTask("lookup")}
          >
            Jev 反向概念查词（需确认外发）
          </button>
        </div>

        {scanDone && (
          <div style={{ marginTop: 10, display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
            {scanHits.length === 0 ? (
              <span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                未在当前文本中检测到已收录术语或别名。
              </span>
            ) : (
              scanHits.map((h, i) => (
                <Badge
                  key={i}
                  tone={h.matched_label === h.term.pref_label ? "success" : "warn"}
                >
                  命中「{h.matched_label}」→ 标准术语：{h.term.pref_label} ({h.term.slug})
                </Badge>
              ))
            )}
          </div>
        )}

        {outboundReport && (
          <div style={{ marginTop: 12 }}>
            <MarkdownBlock text={outboundReport} />
          </div>
        )}
      </div>

      {/* Term Directory Table */}
      <div className="data-table-wrap">
        {!bundle || bundle.termbase.terms.length === 0 ? (
          <div style={{ padding: 28 }}>
            <EmptyState
              title="术语库暂无词条"
              description="建立统一的概念词条、角色译本与常见误解边界，可有效消除人与 AI 协作中的语义漂移。"
            />
          </div>
        ) : (
          <table className="data-table">
            <thead>
              <tr>
                <th>概念标识</th>
                <th>标准术语</th>
                <th>常见别名</th>
                <th>架构层级</th>
                <th>状态</th>
                <th>核心定义</th>
                <th>操作</th>
              </tr>
            </thead>
            <tbody>
              {bundle.termbase.terms.map((t) => (
                <tr key={t.slug}>
                  <td className="tcer-mono">{t.slug}</td>
                  <td>
                    <div style={{ fontWeight: 600 }}>{t.pref_label}</div>
                    {t.term_en && (
                      <div style={{ fontSize: 11, color: "var(--fg-muted)" }}>
                        {t.term_en}
                      </div>
                    )}
                  </td>
                  <td>{(t.alt_labels || []).join("、") || "-"}</td>
                  <td>
                    <Badge tone="neutral">{mdaLayerLabel(t.mda_layer)}</Badge>
                  </td>
                  <td>
                    <Badge
                      tone={
                        t.status === "active"
                          ? "success"
                          : t.status === "deprecated"
                            ? "danger"
                            : "warn"
                      }
                    >
                      {termStatusLabel(t.status)}
                    </Badge>
                  </td>
                  <td style={{ maxWidth: 360 }}>{t.definition}</td>
                  <td>
                    <div style={{ display: "flex", gap: 6 }}>
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={() => openEditor(t)}
                      >
                        编辑
                      </button>
                      <button
                        type="button"
                        className="btn btn-sm btn-danger"
                        onClick={async () => {
                          const next = await desktopApi.deleteTermbaseEntry(
                            t.slug,
                          );
                          setBundle(next);
                        }}
                      >
                        删除
                      </button>
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>

      {/* Term Editor Modal */}
      <Modal
        open={editing !== null}
        title={origSlug ? `编辑术语：${origSlug}` : "新建术语词条"}
        onClose={() => setEditing(null)}
        footer={
          <>
            <button
              type="button"
              className="btn"
              onClick={() => setEditing(null)}
            >
              取消
            </button>
            <button
              type="button"
              className="btn btn-primary"
              onClick={handleSaveEntry}
            >
              保存词条
            </button>
          </>
        }
      >
        {editing && (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr 1fr", gap: 10 }}>
              <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span>唯一标识（小写字母/连字符）</span>
                <input
                  className="input"
                  placeholder="例如 hot-patch"
                  value={editing.slug}
                  onChange={(e) =>
                    setEditing({ ...editing, slug: e.target.value })
                  }
                />
              </label>
              <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span>标准中文术语</span>
                <input
                  className="input"
                  placeholder="例如 在线热补丁"
                  value={editing.pref_label}
                  onChange={(e) =>
                    setEditing({ ...editing, pref_label: e.target.value })
                  }
                />
              </label>
              <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span>英文对照（可选）</span>
                <input
                  className="input"
                  placeholder="例如 Live Hot Patch"
                  value={editing.term_en}
                  onChange={(e) =>
                    setEditing({ ...editing, term_en: e.target.value })
                  }
                />
              </label>
            </div>

            <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr 1fr", gap: 10 }}>
              <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span>词条状态</span>
                <select
                  className="select"
                  value={editing.status}
                  onChange={(e) =>
                    setEditing({ ...editing, status: e.target.value })
                  }
                >
                  <option value="active">生效</option>
                  <option value="draft">草稿</option>
                  <option value="deprecated">已废弃</option>
                </select>
              </label>
              <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span>架构层级</span>
                <select
                  className="select"
                  value={editing.mda_layer}
                  onChange={(e) =>
                    setEditing({ ...editing, mda_layer: e.target.value })
                  }
                >
                  <option value="mechanics">机制层</option>
                  <option value="dynamics">动态层</option>
                  <option value="aesthetics">体验层</option>
                </select>
              </label>
              <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span>负责人</span>
                <input
                  className="input"
                  value={editing.owner}
                  onChange={(e) =>
                    setEditing({ ...editing, owner: e.target.value })
                  }
                />
              </label>
            </div>

            <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span>常见别名列表（逗号分隔）</span>
              <input
                className="input"
                placeholder="例如 热更新, 动态替换"
                value={aliasesText}
                onChange={(e) => setAliasesText(e.target.value)}
              />
            </label>

            <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span>权威定义</span>
              <textarea
                className="textarea"
                value={editing.definition}
                onChange={(e) =>
                  setEditing({ ...editing, definition: e.target.value })
                }
              />
            </label>

            <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span>补充说明 / 边界备注（可选）</span>
              <input
                className="input"
                value={editing.notes}
                onChange={(e) =>
                  setEditing({ ...editing, notes: e.target.value })
                }
              />
            </label>
          </div>
        )}
      </Modal>

      <OutboundConfirmModal
        open={outboundTask !== null}
        task={outboundTask ?? ""}
        sessionIndex={null}
        inputText={scanInput}
        onClose={() => setOutboundTask(null)}
        onCompleted={(res) => setOutboundReport(res.markdown)}
      />
    </div>
  );
}

/* ==========================================================================
   2. Global Artifacts Index (会话产物索引)
   ========================================================================== */

function artifactFileName(path: string): string {
  return path.split(/[/\\]/).pop() || path;
}

function artifactKindLabel(kind: string): string {
  switch (kind) {
    case "brain_doc":
      return "调研与规划稿";
    case "scratch":
      return "草稿与脚本";
    case "teamwork":
      return "多代理协作";
    case "plan":
      return "架构方案";
    default:
      return kind || "会话产物";
  }
}

export function ArtifactsView() {
  const [items, setItems] = useState<Artifact[]>([]);
  const [loading, setLoading] = useState(false);
  const [search, setSearch] = useState("");
  const [selected, setSelected] = useState<Artifact | null>(null);
  const [preview, setPreview] = useState<string>("");

  const handleSelect = async (a: Artifact) => {
    setSelected(a);
    setPreview("正在读取产物内容…");
    try {
      const txt = await desktopApi.readArtifactPreview(a.path);
      setPreview(txt);
    } catch (err) {
      setPreview(`读取失败：${String(err)}`);
    }
  };

  const load = () => {
    setLoading(true);
    desktopApi
      .collectArtifacts()
      .then((res) => {
        setItems(res);
        if (res.length > 0 && !selected) {
          handleSelect(res[0]);
        }
      })
      .catch(() => {})
      .finally(() => setLoading(false));
  };

  useEffect(() => {
    load();
  }, []);

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return items;
    return items.filter((a) => {
      const fname = artifactFileName(a.path).toLowerCase();
      return (
        fname.includes(q) ||
        (a.project || "").toLowerCase().includes(q) ||
        (a.session_title || "").toLowerCase().includes(q) ||
        (a.kind || "").toLowerCase().includes(q)
      );
    });
  }, [items, search]);

  const selName = selected ? artifactFileName(selected.path) : "";

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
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
          <h2 style={{ margin: 0, fontSize: 16 }}>会话产物浏览</h2>
          <div style={{ fontSize: 12, color: "var(--fg-secondary)", marginTop: 3 }}>
            汇总写入代码仓库之外的设计方案、调研记录与子代理草稿（共 {items.length} 份）。
          </div>
        </div>
        <div style={{ display: "flex", gap: 8 }}>
          <input
            type="search"
            className="input"
            placeholder="搜索文件名、会话标题或项目…"
            style={{ width: 230 }}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
          <button
            type="button"
            className="btn"
            disabled={loading}
            onClick={load}
          >
            刷新索引
          </button>
        </div>
      </div>

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "minmax(340px, 1fr) minmax(380px, 1.35fr)",
          gap: 14,
          minHeight: 520,
        }}
      >
        <div className="data-table-wrap" style={{ maxHeight: "74vh", overflowY: "auto" }}>
          {filtered.length === 0 ? (
            <div style={{ padding: 24 }}>
              <EmptyState title="未发现本地会话产物文件" />
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>来源</th>
                  <th>产物文件</th>
                  <th>类型</th>
                  <th className="num">大小</th>
                </tr>
              </thead>
              <tbody>
                {filtered.map((a) => {
                  const fname = artifactFileName(a.path);
                  return (
                    <tr
                      key={a.path}
                      style={{
                        cursor: "pointer",
                        background:
                          selected?.path === a.path
                            ? "var(--bg-active)"
                            : undefined,
                      }}
                      onClick={() => handleSelect(a)}
                    >
                      <td>
                        <SourceBadge source={a.source} />
                      </td>
                      <td>
                        <div style={{ fontWeight: 600 }}>{fname}</div>
                        <div style={{ fontSize: 11, color: "var(--fg-muted)" }}>
                          {a.project || a.session_title || a.session_id}
                        </div>
                      </td>
                      <td>
                        <Badge tone="neutral">{artifactKindLabel(a.kind)}</Badge>
                      </td>
                      <td className="num">
                        {(a.size / 1024).toFixed(1)} KB
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>

        <div className="card" style={{ maxHeight: "74vh", overflowY: "auto" }}>
          {!selected ? (
            <EmptyState
              title="点击左侧产物条目即可实时预览内容"
              description="支持 Markdown 富排版渲染与代码全文一键复制。"
            />
          ) : (
            <div>
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  marginBottom: 12,
                  paddingBottom: 10,
                  borderBottom: "1px solid var(--border-subtle)",
                }}
              >
                <div>
                  <div style={{ fontWeight: 650, fontSize: 14 }}>{selName}</div>
                  <div
                    className="tcer-mono"
                    style={{ fontSize: 11, color: "var(--fg-muted)", wordBreak: "break-all" }}
                  >
                    {selected.path}
                  </div>
                </div>
                <CopyButton text={preview} label="复制全文" />
              </div>
              {selName.toLowerCase().endsWith(".md") ? (
                <MarkdownBlock text={preview} />
              ) : (
                <CodeBlock title={selName} code={preview} maxHeight={540} />
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

/* ==========================================================================
   3. Cross-Source Weekly Report (跨源工作回顾周报)
   ========================================================================== */

export function WeeklyView() {
  const [preset, setPreset] = useState("this_week");
  const [workdayOnly, setWorkdayOnly] = useState(false);
  const [source, setSource] = useState("all");
  const [customSince, setCustomSince] = useState("");
  const [customUntil, setCustomUntil] = useState("");
  const [bundle, setBundle] = useState<WeeklyBundleDto | null>(null);
  const [polishedMd, setPolishedMd] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [confirmOpen, setConfirmOpen] = useState(false);

  const generate = () => {
    setLoading(true);
    setPolishedMd(null);
    desktopApi
      .collectWeekly({
        preset,
        workdayOnly,
        customSince,
        customUntil,
        source,
      })
      .then((res) => setBundle(res))
      .catch(() => {})
      .finally(() => setLoading(false));
  };

  useEffect(() => {
    if (preset !== "custom") {
      generate();
    }
  }, [preset, workdayOnly, source]);

  const activeMd = polishedMd || bundle?.offline_markdown || "";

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
        <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
          <select
            className="select"
            value={preset}
            onChange={(e) => setPreset(e.target.value)}
          >
            <option value="this_week">本周迭代（周六 ~ 周五）</option>
            <option value="last_week">上周迭代</option>
            <option value="biweekly">近两周</option>
            <option value="custom">自定义日期区间</option>
          </select>

          {preset === "custom" && (
            <>
              <input
                type="date"
                className="input"
                value={customSince}
                onChange={(e) => setCustomSince(e.target.value)}
              />
              <span>~</span>
              <input
                type="date"
                className="input"
                value={customUntil}
                onChange={(e) => setCustomUntil(e.target.value)}
              />
            </>
          )}

          <select
            className="select"
            value={source}
            onChange={(e) => setSource(e.target.value)}
          >
            <option value="all">全部数据源（六原生 + T3 编排流）</option>
            <option value="claude">Claude Code</option>
            <option value="codex">Codex</option>
            <option value="opencode">OpenCode</option>
            <option value="omp">Oh My Pi</option>
            <option value="pi">Pi</option>
            <option value="antigravity">Antigravity</option>
            <option value="t3">T3 Code</option>
          </select>

          <label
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
              checked={workdayOnly}
              onChange={(e) => setWorkdayOnly(e.target.checked)}
            />
            仅统计工作日
          </label>

          <button
            type="button"
            className="btn"
            disabled={loading}
            onClick={generate}
          >
            {loading ? "汇总中…" : "重新生成周报"}
          </button>
        </div>

        <div style={{ display: "flex", gap: 8 }}>
          {activeMd && (
            <>
              <CopyButton text={activeMd} label="复制周报" />
              <button
                type="button"
                className="btn"
                onClick={() =>
                  triggerBrowserDownload(
                    `tcer-weekly-${bundle?.aggregate.since || "report"}.md`,
                    "text/markdown; charset=utf-8",
                    activeMd,
                  )
                }
              >
                下载 Markdown
              </button>
            </>
          )}
          <button
            type="button"
            className="btn btn-primary"
            disabled={!bundle || bundle.aggregate.total_sessions === 0}
            onClick={() => setConfirmOpen(true)}
          >
            智能归纳润色（需确认外发）
          </button>
        </div>
      </div>

      {bundle && (
        <>
          <div className="kpi-grid">
            <KpiCard
              label="统计区间"
              value={`${bundle.aggregate.since} ~ ${bundle.aggregate.until}`}
              sub={`${bundle.aggregate.title_label}，活跃 ${bundle.aggregate.active_days} 天`}
            />
            <KpiCard
              label="活跃会话 / 工作流"
              value={String(bundle.aggregate.total_sessions)}
              sub={`真实用户提问 ${(bundle.aggregate.total_prompts ?? 0).toLocaleString()} 条`}
            />
            <KpiCard
              label="区间总成本"
              value={`$${bundle.aggregate.total_cost.toFixed(2)}`}
              sub={`总 Token ${bundle.aggregate.total_tokens.toLocaleString()}`}
            />
            <KpiCard
              label="区间净增代码行"
              value={bundle.aggregate.total_net_loc.toLocaleString()}
              sub={`涉及工程项目 ${(bundle.aggregate.project_summaries || []).length} 个`}
            />
          </div>

          <div className="card">
            <MarkdownBlock text={activeMd} />
          </div>
        </>
      )}

      <OutboundConfirmModal
        open={confirmOpen}
        task="weekly"
        sessionIndex={null}
        onClose={() => setConfirmOpen(false)}
        onCompleted={(res) => setPolishedMd(res.markdown)}
      />
    </div>
  );
}

/* ==========================================================================
   4. Official-CLI-First Delete / Hide Modal (AGENTS.md #47)
   ========================================================================== */

export function DeleteModal({
  open,
  projectRef,
  identities,
  wholeProject,
  hiddenEntries,
  onClose,
  onCompleted,
}: {
  open: boolean;
  projectRef: ProjectRef | null;
  identities: SessionIdentity[];
  wholeProject: boolean;
  hiddenEntries: HiddenEntry[];
  onClose: () => void;
  onCompleted: (hidden: HiddenEntry[]) => void;
}) {
  const [preview, setPreview] = useState<DeletePreviewDto | null>(null);
  const [outcome, setOutcome] = useState<DeleteOutcomeDto | null>(null);
  const [running, setRunning] = useState(false);

  useEffect(() => {
    if (!open) return;
    setOutcome(null);
    desktopApi
      .previewDelete(projectRef, identities, wholeProject)
      .then((res) => setPreview(res))
      .catch(() => {});
  }, [open, projectRef, identities, wholeProject]);

  const executableCount = preview
    ? preview.items.filter((x) => x.effective_mode !== "unsupported").length
    : 0;

  return (
    <Modal
      open={open}
      large
      title={wholeProject ? "清理项目全部会话（官方命令优先）" : "清理 / 隐藏会话（官方命令优先）"}
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>
            关闭
          </button>
          {!outcome && executableCount > 0 && (
            <button
              type="button"
              className="btn btn-danger"
              disabled={running}
              onClick={async () => {
                setRunning(true);
                try {
                  const res = await desktopApi.executeDelete(
                    projectRef,
                    identities,
                    wholeProject,
                  );
                  setOutcome(res);
                  onCompleted(res.hidden_entries);
                } finally {
                  setRunning(false);
                }
              }}
            >
              {running ? "正在执行清理…" : `确认执行 (${executableCount} 项)`}
            </button>
          )}
        </>
      }
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        {preview && (
          <>
            <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
              {Object.entries(preview.mode_counts).map(([m, cnt]) => (
                <Badge
                  key={m}
                  tone={
                    m === "official"
                      ? "native"
                      : m === "hidden"
                        ? "orch"
                        : m === "unsupported"
                          ? "warn"
                          : "danger"
                  }
                >
                  {m === "official"
                    ? `官方 CLI 清理: ${cnt}`
                    : m === "physical"
                      ? `对齐官方范围直接删除: ${cnt}`
                      : m === "hidden"
                        ? `TCER 隐藏 (T3 数据库保护): ${cnt}`
                        : `无官方途径（保留不删）: ${cnt}`}
                </Badge>
              ))}
            </div>

            {preview.project_commands.length > 0 && (
              <CodeBlock
                title="将执行的项目级官方 CLI 命令"
                code={preview.project_commands.join("\n")}
                maxHeight={140}
              />
            )}

            <div className="data-table-wrap">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>会话</th>
                    <th>执行方式</th>
                    <th>官方命令 / 详细说明</th>
                  </tr>
                </thead>
                <tbody>
                  {preview.items.map((item) => (
                    <tr key={`${item.identity.source}-${item.identity.key}`}>
                      <td>
                        <div style={{ fontWeight: 600 }}>
                          {item.identity.title || item.identity.key}
                        </div>
                        <div
                          className="tcer-mono"
                          style={{ fontSize: 11, color: "var(--fg-muted)" }}
                        >
                          [{item.identity.source}] {item.identity.key}
                        </div>
                      </td>
                      <td>
                        <Badge
                          tone={
                            item.effective_mode === "unsupported"
                              ? "warn"
                              : item.effective_mode === "hidden"
                                ? "orch"
                                : "native"
                          }
                        >
                          {deleteModeLabel(item.effective_mode)}
                        </Badge>
                      </td>
                      <td style={{ fontSize: 12, whiteSpace: "pre-wrap" }}>
                        {item.official_command ? (
                          <code>{item.official_command}</code>
                        ) : item.unsupported_reason ? (
                          item.unsupported_reason
                        ) : item.unavailable_reason ? (
                          `${item.unavailable_reason}（回退直接物理清理）`
                        ) : item.effective_mode === "hidden" ? (
                          "T3 Code 为事件溯源数据库，将在 TCER 本地隐藏且可随时恢复"
                        ) : (
                          "对齐官方范围直接清理本地会话文件"
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </>
        )}

        {outcome && (
          <div className="card">
            <div style={{ fontWeight: 600, marginBottom: 6 }}>
              执行结果：成功 {outcome.results.length} 项，失败{" "}
              {outcome.errors.length} 项
            </div>
            {outcome.errors.map((e) => (
              <div key={e.key} style={{ color: "#fca5a5", fontSize: 12 }}>
                [{e.key}] {e.message}
              </div>
            ))}
          </div>
        )}

        {hiddenEntries.length > 0 && (
          <div className="data-table-wrap">
            <div
              style={{
                padding: "8px 12px",
                fontWeight: 600,
                borderBottom: "1px solid var(--border-subtle)",
              }}
            >
              已隐藏的编排流记录 ({hiddenEntries.length})
            </div>
            <table className="data-table">
              <tbody>
                {hiddenEntries.map((h) => (
                  <tr key={`${h.source}-${h.key}`}>
                    <td>
                      <SourceBadge source={h.source} /> {h.title || h.key}
                    </td>
                    <td style={{ textAlign: "right" }}>
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={async () => {
                          const next = await desktopApi.unhideSession(
                            h.source,
                            h.key,
                          );
                          onCompleted(next);
                        }}
                      >
                        恢复显示
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </Modal>
  );
}

/* ==========================================================================
   5. Team Server Upload, Export & Update Modals
   ========================================================================== */

export function UploadModal({
  open,
  initialConfig,
  onClose,
}: {
  open: boolean;
  initialConfig: StoredUploadConfig;
  onClose: () => void;
}) {
  const [url, setUrl] = useState(initialConfig.url);
  const [token, setToken] = useState(initialConfig.auth_token);
  const [detail, setDetail] = useState(initialConfig.detail);
  const [autoUpload] = useState(initialConfig.auto_upload);
  const [semanticConsent, setSemanticConsent] = useState(
    initialConfig.semantic_consent,
  );
  const [preview, setPreview] = useState<UploadPreviewDto | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [uploading, setUploading] = useState(false);

  useEffect(() => {
    if (!open) return;
    setStatus(null);
    desktopApi
      .previewUploadPayload(detail, semanticConsent)
      .then((res) => setPreview(res))
      .catch((err) => setStatus(String(err)));
  }, [open, detail, semanticConsent]);

  return (
    <Modal
      open={open}
      large
      title="上传至 TCER 团队服务端"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>
            关闭
          </button>
          <button
            type="button"
            className="btn"
            onClick={async () => {
              await desktopApi.saveUploadConfig({
                url,
                authToken: token,
                detail,
                autoUpload,
                semanticConsent,
              });
              setStatus("上传配置已保存");
            }}
          >
            仅保存配置
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={uploading || !url.trim()}
            onClick={async () => {
              setUploading(true);
              setStatus(null);
              try {
                await desktopApi.saveUploadConfig({
                  url,
                  authToken: token,
                  detail,
                  autoUpload,
                  semanticConsent,
                });
                const inserted = await desktopApi.executeUpload({
                  serverUrl: url,
                  token,
                  detail,
                  semanticConsent,
                });
                setStatus(`上传成功，服务端已写入 ${inserted} 条记录！`);
              } catch (err) {
                setStatus(`上传失败：${String(err)}`);
              } finally {
                setUploading(false);
              }
            }}
          >
            {uploading ? "上传中…" : "确认上传当前项目"}
          </button>
        </>
      }
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 10 }}>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>团队服务端地址（例如 http://127.0.0.1:8890）</span>
            <input
              className="input"
              value={url}
              onChange={(e) => setUrl(e.target.value)}
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span>长期上传令牌 (tcer_...)</span>
            <input
              type="password"
              className="input"
              value={token}
              onChange={(e) => setToken(e.target.value)}
            />
          </label>
        </div>

        <div style={{ display: "flex", gap: 18, flexWrap: "wrap" }}>
          <label style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
            <input
              type="checkbox"
              checked={detail}
              onChange={(e) => setDetail(e.target.checked)}
            />
            包含单会话明细（默认作为私有会话上传）
          </label>
          <label style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
            <input
              type="checkbox"
              checked={semanticConsent}
              onChange={(e) => setSemanticConsent(e.target.checked)}
            />
            允许服务端进行团队概念词分析（可随时撤回并清除）
          </label>
        </div>

        {status && (
          <div className="card" style={{ fontSize: 12.5 }}>
            {status}
          </div>
        )}

        {preview && (
          <CodeBlock
            title={`上传数据明文预览 (${preview.project_name}，${preview.session_count} 会话，${(
              preview.payload_bytes / 1024
            ).toFixed(1)} KB)`}
            code={preview.payload_preview}
            maxHeight={260}
          />
        )}
      </div>
    </Modal>
  );
}

export function ExportModal({
  open,
  sessionIndex,
  onClose,
}: {
  open: boolean;
  sessionIndex: number | null;
  onClose: () => void;
}) {
  const [error, setError] = useState<string | null>(null);

  const runExport = async (
    kind: "project" | "session",
    format: "html" | "csv" | "json" | "md",
  ) => {
    setError(null);
    try {
      const res = await desktopApi.exportReport({
        kind,
        format,
        sessionIndex,
      });
      triggerBrowserDownload(res.filename, res.mime_type, res.content);
      onClose();
    } catch (err) {
      setError(String(err));
    }
  };

  return (
    <Modal open={open} title="导出指标报告与原始数据" onClose={onClose}>
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        {error && (
          <div className="card" style={{ color: "#fca5a5" }}>
            {error}
          </div>
        )}
        <div className="card">
          <div style={{ fontWeight: 600, marginBottom: 8 }}>项目级完整报告</div>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => runExport("project", "html")}
            >
              导出 HTML 报告
            </button>
            <button
              type="button"
              className="btn"
              onClick={() => runExport("project", "csv")}
            >
              导出 CSV 表格
            </button>
            <button
              type="button"
              className="btn"
              onClick={() => runExport("project", "json")}
            >
              导出 JSON 数据
            </button>
            <button
              type="button"
              className="btn"
              onClick={() => runExport("project", "md")}
            >
              导出 Markdown 摘要
            </button>
          </div>
        </div>

        {sessionIndex !== null && (
          <div className="card">
            <div style={{ fontWeight: 600, marginBottom: 8 }}>
              当前选中单会话 (#{sessionIndex + 1})
            </div>
            <div style={{ display: "flex", gap: 8 }}>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => runExport("session", "html")}
              >
                单会话 HTML 报告
              </button>
              <button
                type="button"
                className="btn"
                onClick={() => runExport("session", "json")}
              >
                单会话 JSON
              </button>
            </div>
          </div>
        )}
      </div>
    </Modal>
  );
}

export function UpdateModal({
  open,
  onClose,
}: {
  open: boolean;
  onClose: () => void;
}) {
  const [info, setInfo] = useState<UpdateCheckDto | null>(null);
  const [checking, setChecking] = useState(false);
  const [applying, setApplying] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setChecking(true);
    setMsg(null);
    desktopApi
      .checkUpdate()
      .then((res) => setInfo(res))
      .catch((err) => setMsg(String(err)))
      .finally(() => setChecking(false));
  }, [open]);

  return (
    <Modal open={open} title="检查版本更新（GitHub Releases）" onClose={onClose}>
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        {checking ? (
          <div>正在查询最新稳定版发布记录…</div>
        ) : info ? (
          <>
            <div style={{ display: "flex", gap: 16, flexWrap: "wrap" }}>
              <span>
                当前版本：<strong className="tcer-mono">{info.current_version}</strong>
              </span>
              {info.release && (
                <span>
                  远端最新：<strong className="tcer-mono">{info.release.tag}</strong>
                </span>
              )}
            </div>
            {info.has_update ? (
              <div className="card">
                <div style={{ fontWeight: 600, marginBottom: 6 }}>
                  发现新版本 {info.release?.tag}
                </div>
                <div style={{ whiteSpace: "pre-wrap", fontSize: 12.5 }}>
                  {info.rendered_notes}
                </div>
                {info.platform_asset_name && (
                  <div style={{ marginTop: 12 }}>
                    <button
                      type="button"
                      className="btn btn-primary"
                      disabled={applying}
                      onClick={async () => {
                        setApplying(true);
                        try {
                          const res = await desktopApi.applyUpdate();
                          setMsg(res);
                        } catch (err) {
                          setMsg(String(err));
                        } finally {
                          setApplying(false);
                        }
                      }}
                    >
                      {applying
                        ? "正在下载更新包…"
                        : `直接更新 (${info.platform_asset_name})`}
                    </button>
                  </div>
                )}
              </div>
            ) : (
              <div className="card">当前已是最新版本（或远端暂无更新发布）。</div>
            )}
          </>
        ) : null}
        {msg && <div className="card">{msg}</div>}
      </div>
    </Modal>
  );
}

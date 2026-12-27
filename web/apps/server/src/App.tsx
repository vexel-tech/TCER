import React, { Suspense, lazy, useEffect, useState } from "react";
import {
  Activity,
  BarChart3,
  BookOpen,
  Compass,
  DollarSign,
  Info,
  KeyRound,
  Layers,
  ListTree,
  LogOut,
  RotateCcw,
  Settings2,
  ShieldAlert,
  Stethoscope,
  Users,
} from "lucide-react";
import { Badge, ErrorBoundary, SegmentedTabs, ToastHost } from "@tcer/ui";
import {
  consumeFeishuCallback,
  getStoredToken,
  localizeServerError,
  onUnauthorized,
  serverApi,
  setStoredToken,
  type GlobalFilters,
} from "./api";
import {
  DiagnosisAndLabBoard,
  EngineeringBoard,
  ExecBoard,
  ProjectsBoard,
  SessionsBoard,
} from "./views/TelemetryBoards";

const ConceptsMeView = lazy(() =>
  import("./views/ConceptAlignmentViews").then((m) => ({
    default: m.ConceptsMeView,
  })),
);
const ConceptsOrgView = lazy(() =>
  import("./views/ConceptAlignmentViews").then((m) => ({
    default: m.ConceptsOrgView,
  })),
);
const ConceptsDiagView = lazy(() =>
  import("./views/ConceptAlignmentViews").then((m) => ({
    default: m.ConceptsDiagView,
  })),
);
const ConceptsAdminView = lazy(() =>
  import("./views/ConceptAlignmentViews").then((m) => ({
    default: m.ConceptsAdminView,
  })),
);
const SettingsAndAdminViews = lazy(() =>
  import("./views/ConceptAlignmentViews").then((m) => ({
    default: m.SettingsAndAdminViews,
  })),
);

type ServerNav =
  | "projects"
  | "exec"
  | "engineering"
  | "diagnosis"
  | "sessions"
  | "concepts_me"
  | "concepts_org"
  | "concepts_diag"
  | "concepts_admin"
  | "aliases"
  | "tokens"
  | "rbac";

function roleLabel(role: string): string | null {
  switch (role) {
    case "admin":
      return "站点管理员";
    case "manager":
      return "团队管理者";
    case "reviewer":
      return "概念评审员";
    case "concept_owner":
      return "概念负责人";
    case "member":
      return null;
    default:
      return role;
  }
}

const NAV_TITLES: Record<ServerNav, { title: string; hint: string }> = {
  projects: {
    title: "项目总览",
    hint: "跨项目 AI 渗透率、效率回报倍数与离群分诊",
  },
  exec: {
    title: "投入产出",
    hint: "每日成本产出趋势、分位数分布与缓存反事实净节省",
  },
  engineering: {
    title: "工程效能",
    hint: "质量与采用趋势、薄弱点聚焦、成员与模型协作矩阵",
  },
  diagnosis: {
    title: "诊断实验",
    hint: "六域自动健康诊断、配置建议与分层重采样对照实验室",
  },
  sessions: {
    title: "会话明细",
    hint: "已上传会话检索、公开/私有可见性控制与取证详情抽屉",
  },
  concepts_me: {
    title: "我的概念",
    hint: "仅本人或显式授权同伴可见的概念使用谱系、误读记录与访问审计",
  },
  concepts_org: {
    title: "团队概念",
    hint: "团队权威术语基线、项目规则片段生成、共现关联与候选新词队列",
  },
  concepts_diag: {
    title: "概念诊断",
    hint: "满足 ≥5 人聚合披露门禁的高误读损耗概念、上下文覆盖与干预前后对照",
  },
  concepts_admin: {
    title: "概念治理",
    hint: "词条变更提案审批、基线质疑澄清反哺、术语库同步与基准文档入库",
  },
  aliases: {
    title: "归并别名配置",
    hint: "项目名称、模型标识与成员姓名的多源标准归并映射",
  },
  tokens: {
    title: "长期上传令牌",
    hint: "签发与吊销桌面端自动化上传专用令牌（服务端仅存哈希指纹）",
  },
  rbac: {
    title: "成员角色、职能与词库治理",
    hint: "站点角色授权、成员职能档案维护、停用词配置与概念全量重算",
  },
};

export function App() {
  const [loginCfg, setLoginCfg] = useState<{
    password_login: boolean;
    feishu_login: boolean;
  }>({ password_login: true, feishu_login: false });

  const [authedUser, setAuthedUser] = useState<{
    username: string;
    name: string;
    kind: string;
  } | null>(null);
  const [checkingAuth, setCheckingAuth] = useState(true);

  const [usernameInput, setUsernameInput] = useState("");
  const [passwordInput, setPasswordInput] = useState("");
  const [loginError, setLoginError] = useState<string | null>(null);

  const [nav, setNav] = useState<ServerNav>("projects");
  const [filters, setFilters] = useState<GlobalFilters>({
    days: 30,
    persons: [],
    projects: [],
  });
  const [filterOptions, setFilterOptions] = useState<{
    persons: string[];
    projects: string[];
  }>({ persons: [], projects: [] });

  const [roles, setRoles] = useState<string[]>([]);
  const [grantedBy, setGrantedBy] = useState<string[]>([]);
  const [functionsMap, setFunctionsMap] = useState<Record<string, string>>({});

  const bootstrapSession = async () => {
    try {
      const me = await serverApi.me();
      setAuthedUser(me);
      const [flt, who] = await Promise.all([
        serverApi
          .filters()
          .catch(() => ({ persons: [], projects: [], models: [] })),
        serverApi.conceptsWhoami().catch(() => ({
          username: me.username,
          roles: [],
          role_labels: {},
          granted_by: [],
          functions: {},
          doc_kinds: {},
        })),
      ]);
      setFilterOptions({
        persons: flt.persons || [],
        projects: flt.projects || [],
      });
      setRoles(who.roles || []);
      setGrantedBy(who.granted_by || []);
      setFunctionsMap(who.functions || {});
    } catch {
      setAuthedUser(null);
    } finally {
      setCheckingAuth(false);
    }
  };

  useEffect(() => {
    onUnauthorized(() => setAuthedUser(null));
    const cb = consumeFeishuCallback();
    if (cb.error) setLoginError(localizeServerError(cb.error));

    serverApi
      .getConfig()
      .then(setLoginCfg)
      .catch(() => {});

    if (getStoredToken()) {
      bootstrapSession();
    } else {
      setCheckingAuth(false);
    }
  }, []);

  const handleLogin = async (e: React.FormEvent) => {
    e.preventDefault();
    setLoginError(null);
    try {
      const res = await serverApi.login(usernameInput, passwordInput);
      setStoredToken(res.token);
      setCheckingAuth(true);
      await bootstrapSession();
    } catch (err) {
      setLoginError(
        localizeServerError(err instanceof Error ? err.message : String(err)),
      );
    }
  };

  const applyFilterPatch = (patch: Partial<GlobalFilters>) => {
    setFilters((prev) => ({ ...prev, ...patch }));
  };

  if (checkingAuth) {
    return (
      <div
        style={{
          height: "100vh",
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          color: "var(--fg-secondary)",
        }}
      >
        正在校验 TCER 团队服务端会话…
      </div>
    );
  }

  if (!authedUser) {
    return (
      <div
        style={{
          height: "100vh",
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          background:
            "radial-gradient(circle at 50% 20%, rgba(59, 130, 246, 0.14), #0b0d12 65%)",
          padding: 20,
        }}
      >
        <div
          className="card"
          style={{ width: "100%", maxWidth: 420, padding: 26 }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 12,
              marginBottom: 18,
            }}
          >
            <img
              src="/assets/tcer_logo_64.png"
              alt="TCER"
              style={{ width: 38, height: 38 }}
            />
            <div>
              <div style={{ fontWeight: 700, fontSize: 16 }}>
                TCER 团队观测与概念对齐平台
              </div>
              <div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                分层重采样效能分析与隐私门禁术语基线治理
              </div>
            </div>
          </div>

          {loginError && (
            <div
              className="srv-rail-card srv-rail-danger"
              style={{
                color: "#fca5a5",
                marginBottom: 14,
                fontSize: 12.5,
              }}
            >
              {loginError}
            </div>
          )}

          {loginCfg.password_login && (
            <form
              onSubmit={handleLogin}
              style={{ display: "flex", flexDirection: "column", gap: 12 }}
            >
              <label
                style={{ display: "flex", flexDirection: "column", gap: 4 }}
              >
                <span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                  登录账号
                </span>
                <input
                  className="input"
                  autoFocus
                  placeholder="输入成员账号…"
                  value={usernameInput}
                  onChange={(e) => setUsernameInput(e.target.value)}
                />
              </label>
              <label
                style={{ display: "flex", flexDirection: "column", gap: 4 }}
              >
                <span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                  登录密码
                </span>
                <input
                  type="password"
                  className="input"
                  placeholder="输入密码…"
                  value={passwordInput}
                  onChange={(e) => setPasswordInput(e.target.value)}
                />
              </label>
              <button
                type="submit"
                className="btn btn-primary"
                style={{ padding: "8px 14px", marginTop: 4 }}
              >
                登录工作台
              </button>
            </form>
          )}

          {loginCfg.feishu_login && (
            <div style={{ marginTop: 12 }}>
              <a
                href="/api/auth/feishu/start"
                className="btn btn-orch"
                style={{
                  width: "100%",
                  textDecoration: "none",
                  padding: "8px 14px",
                }}
              >
                使用飞书企业账号一键登录
              </a>
            </div>
          )}

          <div
            style={{
              marginTop: 16,
              paddingTop: 12,
              borderTop: "1px solid var(--border-subtle)",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
              fontSize: 11,
              color: "var(--fg-muted)",
            }}
          >
            <span>聚合比率 Σ分子 / Σ分母</span>
            <span>概念隐私保护 R1–R5</span>
          </div>
        </div>
        <ToastHost />
      </div>
    );
  }

  const isManager = roles.includes("manager") || roles.includes("admin");
  const isAdmin = roles.includes("admin");
  const canReview = roles.includes("reviewer") || roles.includes("admin");

  const isTelemetryNav =
    nav === "projects" ||
    nav === "exec" ||
    nav === "engineering" ||
    nav === "diagnosis" ||
    nav === "sessions";
  const isConceptNav =
    nav === "concepts_me" ||
    nav === "concepts_org" ||
    nav === "concepts_diag" ||
    nav === "concepts_admin";

  const hasDimensionFilter =
    filters.projects.length > 0 || filters.persons.length > 0;
  const navMeta = NAV_TITLES[nav];

  return (
    <div className="wb-shell">
      <div className="wb-body">
        {/* Left Navigation Rail */}
        <aside className="wb-activity-bar" style={{ width: 64 }}>
          <div className="wb-activity-logo">
            <img src="/assets/tcer_logo_64.png" alt="TCER" />
          </div>

          <button
            type="button"
            className={`wb-activity-btn ${nav === "projects" ? "active" : ""}`}
            title={NAV_TITLES.projects.hint}
            onClick={() => setNav("projects")}
          >
            <Layers size={17} />
            <span>项目总览</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn ${nav === "exec" ? "active" : ""}`}
            title={NAV_TITLES.exec.hint}
            onClick={() => setNav("exec")}
          >
            <DollarSign size={17} />
            <span>投入产出</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn ${nav === "engineering" ? "active" : ""}`}
            title={NAV_TITLES.engineering.hint}
            onClick={() => setNav("engineering")}
          >
            <BarChart3 size={17} />
            <span>工程效能</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn ${nav === "diagnosis" ? "active" : ""}`}
            title={NAV_TITLES.diagnosis.hint}
            onClick={() => setNav("diagnosis")}
          >
            <Stethoscope size={17} />
            <span>诊断实验</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn ${nav === "sessions" ? "active" : ""}`}
            title={NAV_TITLES.sessions.hint}
            onClick={() => setNav("sessions")}
          >
            <ListTree size={17} />
            <span>会话明细</span>
          </button>

          <div className="wb-activity-divider" />

          <button
            type="button"
            className={`wb-activity-btn orch ${
              nav === "concepts_me" ? "active orch" : ""
            }`}
            title={NAV_TITLES.concepts_me.hint}
            onClick={() => setNav("concepts_me")}
          >
            <Compass size={17} />
            <span>我的概念</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn orch ${
              nav === "concepts_org" ? "active orch" : ""
            }`}
            title={NAV_TITLES.concepts_org.hint}
            onClick={() => setNav("concepts_org")}
          >
            <BookOpen size={17} />
            <span>团队概念</span>
          </button>

          {isManager && (
            <button
              type="button"
              className={`wb-activity-btn orch ${
                nav === "concepts_diag" ? "active orch" : ""
              }`}
              title={NAV_TITLES.concepts_diag.hint}
              onClick={() => setNav("concepts_diag")}
            >
              <ShieldAlert size={17} />
              <span>概念诊断</span>
            </button>
          )}

          <button
            type="button"
            className={`wb-activity-btn orch ${
              nav === "concepts_admin" ? "active orch" : ""
            }`}
            title={NAV_TITLES.concepts_admin.hint}
            onClick={() => setNav("concepts_admin")}
          >
            <Activity size={17} />
            <span>概念治理</span>
          </button>

          <div style={{ flex: 1 }} />

          <button
            type="button"
            className={`wb-activity-btn ${nav === "aliases" ? "active" : ""}`}
            title={NAV_TITLES.aliases.hint}
            onClick={() => setNav("aliases")}
          >
            <Settings2 size={17} />
            <span>归并</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn ${nav === "tokens" ? "active" : ""}`}
            title={NAV_TITLES.tokens.hint}
            onClick={() => setNav("tokens")}
          >
            <KeyRound size={17} />
            <span>令牌</span>
          </button>

          {isAdmin && (
            <button
              type="button"
              className={`wb-activity-btn ${nav === "rbac" ? "active" : ""}`}
              title={NAV_TITLES.rbac.hint}
              onClick={() => setNav("rbac")}
            >
              <Users size={17} />
              <span>权限</span>
            </button>
          )}
        </aside>

        {/* Main Content */}
        <main className="wb-main">
          {/* Context-Aware Global Filter / Redline Topbar */}
          <header className="wb-topbar">
            {isTelemetryNav ? (
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 10,
                  flexWrap: "wrap",
                }}
              >
                <SegmentedTabs
                  tabs={[
                    { id: "7", label: "近 7 天" },
                    { id: "30", label: "近 30 天" },
                    { id: "90", label: "近 90 天" },
                    { id: "all", label: "全部时间" },
                  ]}
                  active={filters.days ? String(filters.days) : "all"}
                  onChange={(v) =>
                    setFilters({
                      ...filters,
                      days: v === "all" ? null : Number(v),
                    })
                  }
                />

                <select
                  className="select tcer-num"
                  value={filters.projects[0] || ""}
                  onChange={(e) =>
                    setFilters({
                      ...filters,
                      projects: e.target.value ? [e.target.value] : [],
                    })
                  }
                >
                  <option value="">
                    全部项目 ({filterOptions.projects.length})
                  </option>
                  {filterOptions.projects.map((p) => (
                    <option key={p} value={p}>
                      项目：{p}
                    </option>
                  ))}
                </select>

                <select
                  className="select tcer-num"
                  value={filters.persons[0] || ""}
                  onChange={(e) =>
                    setFilters({
                      ...filters,
                      persons: e.target.value ? [e.target.value] : [],
                    })
                  }
                >
                  <option value="">
                    全部成员 ({filterOptions.persons.length})
                  </option>
                  {filterOptions.persons.map((p) => (
                    <option key={p} value={p}>
                      成员：{p}
                    </option>
                  ))}
                </select>

                {hasDimensionFilter && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    title="清除当前项目与成员切片筛选"
                    onClick={() =>
                      setFilters((prev) => ({
                        ...prev,
                        projects: [],
                        persons: [],
                      }))
                    }
                  >
                    <RotateCcw size={12} />
                    清除切片
                  </button>
                )}
              </div>
            ) : isConceptNav ? (
              <div className="srv-redline-bar">
                <strong style={{ fontSize: 13.5 }}>{navMeta.title}</strong>
                <Badge
                  tone="orch"
                  title="红线 R1：概念模块绝不读取或关联任何效率指标与评分列，永不用于人员绩效横向排名"
                >
                  R1 零绩效关联
                </Badge>
                <Badge
                  tone="success"
                  title="红线 R2：个人概念视图仅登录本人或本人显式授权的同伴可查阅，管理员无特权直读"
                >
                  R2 个人隔离
                </Badge>
                <Badge
                  tone="orch"
                  title="红线 R3：管理诊断强制 ≥5 人聚合披露门槛，公开候选词要求 ≥3 人且跨 ≥2 项目，原文证据仅取公开会话"
                >
                  R3 聚合 ≥5 人
                </Badge>
                <span
                  className="srv-info-hint"
                  title="红线 R4：受托查看与管理诊断全程写入审计日志；红线 R5：入库前执行 11 类隐私正则脱敏与双路径子代理转录硬隔离"
                >
                  <Info size={12} />
                  R4 审计留痕 / R5 脱敏隔离
                </span>
              </div>
            ) : (
              <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                <strong style={{ fontSize: 13.5 }}>{navMeta.title}</strong>
                <span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                  {navMeta.hint}
                </span>
              </div>
            )}

            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              {roles
                .map((r) => roleLabel(r))
                .filter((lbl): lbl is string => Boolean(lbl))
                .map((lbl) => (
                  <Badge key={lbl} tone="orch">
                    {lbl}
                  </Badge>
                ))}
              <span style={{ fontWeight: 600 }}>{authedUser.name}</span>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => {
                  setStoredToken(null);
                  setAuthedUser(null);
                }}
              >
                <LogOut size={13} />
                退出
              </button>
            </div>
          </header>

          {/* Active View */}
          <div className="wb-stage">
            <ErrorBoundary resetKey={nav}>
              <Suspense
                fallback={
                  <div className="card">正在加载治理与分析模块…</div>
                }
              >
                {nav === "projects" && (
                  <ProjectsBoard
                    filters={filters}
                    onApplyFilter={applyFilterPatch}
                  />
                )}
                {nav === "exec" && (
                  <ExecBoard filters={filters} onApplyFilter={applyFilterPatch} />
                )}
                {nav === "engineering" && (
                  <EngineeringBoard
                    filters={filters}
                    onApplyFilter={applyFilterPatch}
                  />
                )}
                {nav === "diagnosis" && (
                  <DiagnosisAndLabBoard
                    filters={filters}
                    onApplyFilter={applyFilterPatch}
                  />
                )}
                {nav === "sessions" && (
                  <SessionsBoard
                    filters={filters}
                    onApplyFilter={applyFilterPatch}
                  />
                )}
                {nav === "concepts_me" && (
                  <ConceptsMeView
                    username={authedUser.username}
                    grantedBy={grantedBy}
                    functionsMap={functionsMap}
                  />
                )}
                {nav === "concepts_org" && (
                  <ConceptsOrgView
                    canReview={canReview}
                    currentUsername={authedUser.username}
                  />
                )}
                {nav === "concepts_diag" && <ConceptsDiagView />}
                {nav === "concepts_admin" && (
                  <ConceptsAdminView
                    isAdmin={isAdmin}
                    currentUsername={authedUser.username}
                  />
                )}
                {(nav === "aliases" || nav === "tokens" || nav === "rbac") && (
                  <SettingsAndAdminViews tab={nav} isAdmin={isAdmin} />
                )}
              </Suspense>
            </ErrorBoundary>
          </div>
        </main>
      </div>

      <footer className="wb-statusbar">
        <div className="wb-status-group">
          <span>TCER 团队观测台</span>
          <span>聚合比率按 Σ分子 / Σ分母 重算</span>
          <span>概念隐私红线 R1–R5 已启用</span>
        </div>
        <div className="wb-status-group tcer-num">
          {isTelemetryNav && (
            <span>
              窗口：{filters.days ? `近 ${filters.days} 天` : "全部时间"}
              {filters.projects[0] ? `  项目：${filters.projects[0]}` : ""}
              {filters.persons[0] ? `  成员：${filters.persons[0]}` : ""}
            </span>
          )}
          <span>登录身份：{authedUser.username}</span>
        </div>
      </footer>
      <ToastHost />
    </div>
  );
}

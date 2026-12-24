import React, { useEffect, useState } from "react";
import {
  Activity,
  BarChart3,
  BookOpen,
  Compass,
  DollarSign,
  KeyRound,
  Layers,
  ListTree,
  LogOut,
  Settings2,
  ShieldAlert,
  Stethoscope,
  Users,
} from "lucide-react";
import { Badge, ErrorBoundary, SegmentedTabs } from "@tcer/ui";
import {
  consumeFeishuCallback,
  getStoredToken,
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
import {
  ConceptsAdminView,
  ConceptsDiagView,
  ConceptsMeView,
  ConceptsOrgView,
  SettingsAndAdminViews,
} from "./views/ConceptAlignmentViews";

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
        serverApi.filters().catch(() => ({ persons: [], projects: [], models: [] })),
        serverApi
          .conceptsWhoami()
          .catch(() => ({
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
    if (cb.error) setLoginError(cb.error);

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
      setLoginError(String(err));
    }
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
        <div className="card" style={{ width: "100%", maxWidth: 410, padding: 26 }}>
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
              style={{ width: 36, height: 36 }}
            />
            <div>
              <div style={{ fontWeight: 700, fontSize: 16 }}>
                TCER 团队看板
              </div>
              <div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
                团队效能统计与概念词库管理
              </div>
            </div>
          </div>

          {loginError && (
            <div
              className="card"
              style={{
                borderColor: "rgba(239,68,68,0.45)",
                color: "#fca5a5",
                marginBottom: 12,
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
              <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span>账号</span>
                <input
                  className="input"
                  autoFocus
                  value={usernameInput}
                  onChange={(e) => setUsernameInput(e.target.value)}
                />
              </label>
              <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span>密码</span>
                <input
                  type="password"
                  className="input"
                  value={passwordInput}
                  onChange={(e) => setPasswordInput(e.target.value)}
                />
              </label>
              <button
                type="submit"
                className="btn btn-primary"
                style={{ padding: "8px 14px", marginTop: 4 }}
              >
                登录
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
        </div>
      </div>
    );
  }

  const isManager = roles.includes("manager") || roles.includes("admin");
  const isAdmin = roles.includes("admin");
  const canReview = roles.includes("reviewer") || roles.includes("admin");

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
            onClick={() => setNav("projects")}
          >
            <Layers size={17} />
            <span>项目总览</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn ${nav === "exec" ? "active" : ""}`}
            onClick={() => setNav("exec")}
          >
            <DollarSign size={17} />
            <span>投入产出</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn ${nav === "engineering" ? "active" : ""}`}
            onClick={() => setNav("engineering")}
          >
            <BarChart3 size={17} />
            <span>工程效能</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn ${nav === "diagnosis" ? "active" : ""}`}
            onClick={() => setNav("diagnosis")}
          >
            <Stethoscope size={17} />
            <span>诊断实验</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn ${nav === "sessions" ? "active" : ""}`}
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
            onClick={() => setNav("concepts_admin")}
          >
            <Activity size={17} />
            <span>概念治理</span>
          </button>

          <div style={{ flex: 1 }} />

          <button
            type="button"
            className={`wb-activity-btn ${nav === "aliases" ? "active" : ""}`}
            title="归并别名配置"
            onClick={() => setNav("aliases")}
          >
            <Settings2 size={17} />
            <span>归并</span>
          </button>

          <button
            type="button"
            className={`wb-activity-btn ${nav === "tokens" ? "active" : ""}`}
            title="上传令牌管理"
            onClick={() => setNav("tokens")}
          >
            <KeyRound size={17} />
            <span>令牌</span>
          </button>

          {isAdmin && (
            <button
              type="button"
              className={`wb-activity-btn ${nav === "rbac" ? "active" : ""}`}
              title="站点权限管理"
              onClick={() => setNav("rbac")}
            >
              <Users size={17} />
              <span>权限</span>
            </button>
          )}
        </aside>

        {/* Main Content */}
        <main className="wb-main">
          {/* Global Filter & Identity Topbar */}
          <header className="wb-topbar">
            <div style={{ display: "flex", alignItems: "center", gap: 12, flexWrap: "wrap" }}>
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
                className="select"
                value={filters.projects[0] || ""}
                onChange={(e) =>
                  setFilters({
                    ...filters,
                    projects: e.target.value ? [e.target.value] : [],
                  })
                }
              >
                <option value="">全部项目 ({filterOptions.projects.length})</option>
                {filterOptions.projects.map((p) => (
                  <option key={p} value={p}>
                    项目：{p}
                  </option>
                ))}
              </select>

              <select
                className="select"
                value={filters.persons[0] || ""}
                onChange={(e) =>
                  setFilters({
                    ...filters,
                    persons: e.target.value ? [e.target.value] : [],
                  })
                }
              >
                <option value="">全部成员 ({filterOptions.persons.length})</option>
                {filterOptions.persons.map((p) => (
                  <option key={p} value={p}>
                    成员：{p}
                  </option>
                ))}
              </select>
            </div>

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
              {nav === "projects" && <ProjectsBoard filters={filters} />}
              {nav === "exec" && <ExecBoard filters={filters} />}
              {nav === "engineering" && <EngineeringBoard filters={filters} />}
              {nav === "diagnosis" && <DiagnosisAndLabBoard filters={filters} />}
              {nav === "sessions" && <SessionsBoard filters={filters} />}
              {nav === "concepts_me" && (
                <ConceptsMeView
                  username={authedUser.username}
                  grantedBy={grantedBy}
                  functionsMap={functionsMap}
                />
              )}
              {nav === "concepts_org" && (
                <ConceptsOrgView canReview={canReview} />
              )}
              {nav === "concepts_diag" && <ConceptsDiagView />}
              {nav === "concepts_admin" && (
                <ConceptsAdminView isAdmin={isAdmin} />
              )}
              {(nav === "aliases" || nav === "tokens" || nav === "rbac") && (
                <SettingsAndAdminViews tab={nav} isAdmin={isAdmin} />
              )}
            </ErrorBoundary>
          </div>
        </main>
      </div>

      <footer className="wb-statusbar">
        <div className="wb-status-group">
          <span>TCER 团队看板</span>
          <span>聚合比率按 Σ分子 / Σ分母 计算</span>
          <span>概念隐私保护 R1–R5 已启用</span>
        </div>
        <div className="wb-status-group">
          <span>登录身份：{authedUser.username}</span>
        </div>
      </footer>
    </div>
  );
}

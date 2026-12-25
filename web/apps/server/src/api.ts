/**
 * Typed HTTP client for `tcer-server` (`/api/*` & `/api/concepts/*`).
 * Preserves 100% wire compatibility with password login, Feishu OAuth `#feishu=...`
 * hash callback, and long-lived `tcer_...` token management.
 */

const TOKEN_KEY = "tcer_server_token";

export interface GlobalFilters {
  days: number | null; // 7 | 30 | 90 | null (all)
  persons: string[];
  projects: string[];
}

export function getStoredToken(): string | null {
  try {
    return localStorage.getItem(TOKEN_KEY);
  } catch {
    return null;
  }
}

export function setStoredToken(token: string | null): void {
  try {
    if (token) localStorage.setItem(TOKEN_KEY, token);
    else localStorage.removeItem(TOKEN_KEY);
  } catch {
    // ignore
  }
}

/**
 * Check URL fragment `#feishu=token=...&name=...` or query `?feishu_error=...` on startup.
 */
export function consumeFeishuCallback(): {
  token?: string;
  error?: string;
} {
  if (typeof window === "undefined") return {};
  const hash = window.location.hash || "";
  if (hash.startsWith("#feishu=")) {
    const params = new URLSearchParams(hash.slice("#feishu=".length));
    const token = params.get("token") || undefined;
    window.history.replaceState(null, "", window.location.pathname);
    if (token) {
      setStoredToken(token);
      return { token };
    }
  }
  const search = new URLSearchParams(window.location.search);
  const err = search.get("feishu_error") || undefined;
  if (err) {
    window.history.replaceState(null, "", window.location.pathname);
    return { error: err };
  }
  return {};
}

export function buildFilterParams(
  filters: GlobalFilters,
  extra?: Record<string, string | number | undefined | null>,
): string {
  const qs = new URLSearchParams();
  if (filters.days && filters.days > 0) {
    const nowSec = Math.floor(Date.now() / 1000);
    qs.set("start", String(nowSec - filters.days * 86_400));
    qs.set("end", String(nowSec));
  }
  if (filters.persons.length > 0) {
    qs.set("persons", filters.persons.join(","));
  }
  if (filters.projects.length > 0) {
    qs.set("projects", filters.projects.join(","));
  }
  if (extra) {
    for (const [k, v] of Object.entries(extra)) {
      if (v !== undefined && v !== null && String(v) !== "") {
        qs.set(k, String(v));
      }
    }
  }
  const str = qs.toString();
  return str ? `?${str}` : "";
}

let onUnauthorizedCb: (() => void) | null = null;
export function onUnauthorized(cb: () => void): void {
  onUnauthorizedCb = cb;
}

export function localizeServerError(raw: string, status?: number): string {
  const clean = String(raw || "")
    .replace(/^Error:\s*/i, "")
    .trim();
  const lower = clean.toLowerCase();
  if (lower === "invalid credentials") {
    return "账号或密码错误，请重新输入";
  }
  if (lower === "unauthorized") {
    return "登录会话已失效或权限不足，请重新登录";
  }
  if (lower === "username and password required") {
    return "请输入账号与密码";
  }
  if (lower === "not found") {
    return "请求的资源不存在";
  }
  if (lower === "invalid or too-large body") {
    return "请求载荷格式无效或超出大小上限";
  }
  if (
    lower.includes("failed to fetch") ||
    lower.includes("networkerror") ||
    lower.includes("load failed")
  ) {
    return "无法连接团队服务端，请检查网络连接或服务状态";
  }
  if (!clean) {
    return status ? `请求失败 (${status})` : "请求失败";
  }
  return clean;
}

async function req<T = Record<string, unknown>>(
  path: string,
  init?: RequestInit,
): Promise<T> {
  const tok = getStoredToken();
  const headers: Record<string, string> = {
    Accept: "application/json",
    ...(init?.headers as Record<string, string> | undefined),
  };
  if (tok) {
    headers.Authorization = `Bearer ${tok}`;
  }
  if (init?.body && !headers["Content-Type"]) {
    headers["Content-Type"] = "application/json; charset=utf-8";
  }

  let resp: Response;
  try {
    resp = await fetch(path, { ...init, headers });
  } catch (err) {
    throw new Error(
      localizeServerError(err instanceof Error ? err.message : String(err)),
    );
  }
  if (resp.status === 401) {
    if (!path.startsWith("/api/login")) {
      setStoredToken(null);
      onUnauthorizedCb?.();
    }
  }
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok) {
    const rawErr =
      (data && typeof data.error === "string" && data.error) || "";
    throw new Error(localizeServerError(rawErr, resp.status));
  }
  return data as T;
}

export const serverApi = {
  getConfig: () =>
    req<{ password_login: boolean; feishu_login: boolean }>("/api/config"),
  login: (username: string, password: string) =>
    req<{ token: string }>("/api/login", {
      method: "POST",
      body: JSON.stringify({ username, password }),
    }),
  me: () =>
    req<{
      username: string;
      name: string;
      avatar_url: string;
      kind: string;
    }>("/api/me"),
  filters: () =>
    req<{ persons: string[]; projects: string[]; models: string[] }>(
      "/api/filters",
    ),
  projects: (f: GlobalFilters) =>
    req<Record<string, unknown>>(`/api/projects${buildFilterParams(f)}`),
  exec: (f: GlobalFilters) =>
    req<Record<string, unknown>>(`/api/exec${buildFilterParams(f)}`),
  engineering: (f: GlobalFilters) =>
    req<Record<string, unknown>>(`/api/engineering${buildFilterParams(f)}`),
  diagnosis: (f: GlobalFilters) =>
    req<Record<string, unknown>>(`/api/diagnosis${buildFilterParams(f)}`),
  dimensions: () => req<Record<string, unknown>>("/api/dimensions"),
  compare: (f: GlobalFilters, dimension: string, metric: string) =>
    req<Record<string, unknown>>(
      `/api/compare${buildFilterParams(f, { dimension, metric })}`,
    ),
  insights: (f: GlobalFilters) =>
    req<Record<string, unknown>>(`/api/insights${buildFilterParams(f)}`),
  sessions: (f: GlobalFilters) =>
    req<{ sessions: Record<string, unknown>[]; total: number }>(
      `/api/sessions${buildFilterParams(f)}`,
    ),
  sessionDetail: (id: number) =>
    req<Record<string, unknown>>(`/api/session?id=${id}`),
  groupSummary: (f: GlobalFilters, project: string) =>
    req<Record<string, unknown>>(
      `/api/group-summary${buildFilterParams(f, { project })}`,
    ),
  setVisibility: (payload: {
    id?: number;
    project?: string;
    visibility: "private" | "public";
  }) =>
    req<{ ok: boolean; updated?: number }>("/api/visibility", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  getAliases: (kind: "project" | "model" | "person") =>
    req<{ kind: string; aliases: Record<string, string> }>(
      `/api/aliases?kind=${kind}`,
    ),
  setAlias: (kind: string, raws: string[], canonical: string | null) =>
    req<{ ok: boolean }>("/api/aliases", {
      method: "POST",
      body: JSON.stringify({ kind, raws, canonical }),
    }),
  listTokens: () =>
    req<{
      tokens: {
        id: number;
        label: string | null;
        created_at: number;
        last_used_at: number | null;
      }[];
    }>("/api/tokens"),
  createToken: (label: string) =>
    req<{ token: string }>("/api/tokens", {
      method: "POST",
      body: JSON.stringify({ label }),
    }),
  deleteToken: (id: number) =>
    req<{ ok: boolean }>(`/api/tokens?id=${id}`, { method: "DELETE" }),

  /* Concept Alignment Subsystem (/api/concepts/*) */
  conceptsWhoami: () =>
    req<{
      username: string;
      roles: string[];
      role_labels: Record<string, string>;
      granted_by: string[];
      functions: Record<string, string>;
      doc_kinds: Record<string, string>;
    }>("/api/concepts/whoami"),
  conceptsMe: (asOwner?: string) =>
    req<Record<string, unknown>>(
      `/api/concepts/me${
        asOwner ? `?as=${encodeURIComponent(asOwner)}` : ""
      }`,
    ),
  conceptsOrg: () => req<Record<string, unknown>>("/api/concepts/org"),
  conceptDetail: (slug: string) =>
    req<Record<string, unknown>>(
      `/api/concepts/concept?slug=${encodeURIComponent(slug)}`,
    ),
  conceptsDiagnosis: () =>
    req<Record<string, unknown>>("/api/concepts/diagnosis"),
  conceptsProposals: (status = "all") =>
    req<{ proposals: Record<string, unknown>[]; can_review: boolean }>(
      `/api/concepts/proposals?status=${status}`,
    ),
  conceptsDisputes: (status?: string) =>
    req<{ disputes: Record<string, unknown>[] }>(
      `/api/concepts/disputes${
        status ? `?status=${encodeURIComponent(status)}` : ""
      }`,
    ),
  conceptsContext: (project: string, mode: string, slugs?: string) =>
    req<Record<string, unknown>>(
      `/api/concepts/context?project=${encodeURIComponent(
        project,
      )}&mode=${encodeURIComponent(mode)}${
        slugs ? `&slugs=${encodeURURIComponentSafe(slugs)}` : ""
      }`,
    ),
  conceptsInterventions: (project?: string) =>
    req<{
      interventions: Record<string, unknown>[];
      effects: Record<string, unknown>[];
    }>(
      `/api/concepts/context/interventions${
        project ? `?project=${encodeURIComponent(project)}` : ""
      }`,
    ),
  conceptsDocuments: () =>
    req<{
      documents: Record<string, unknown>[];
      kinds: Record<string, string>;
    }>("/api/concepts/documents"),
  conceptsStatus: () => req<Record<string, unknown>>("/api/concepts/status"),
  conceptsRoles: () =>
    req<{
      users: { username: string; display?: string; roles: string[] }[];
      roles: Record<string, string>;
    }>("/api/concepts/roles"),
  conceptsMembers: () =>
    req<{
      members: Record<string, unknown>[];
      roles: Record<string, string>;
      functions: Record<string, string>;
    }>("/api/concepts/members"),
  conceptsProfiles: () =>
    req<{
      profiles: Record<string, unknown>[];
      known_persons: string[];
      functions: Record<string, string>;
    }>("/api/concepts/profiles"),
  conceptsStopwords: () =>
    req<{ words: { word: string; added_by: string }[] }>(
      "/api/concepts/stopwords",
    ),
  conceptsExportTermbase: (draft = false) =>
    req<Record<string, unknown>>(
      `/api/concepts/termbase/export?draft=${draft ? "1" : "0"}`,
    ),
  conceptsPost: <T = Record<string, unknown>>(
    subPath: string,
    payload: Record<string, unknown>,
  ) =>
    req<T>(`/api/concepts${subPath}`, {
      method: "POST",
      body: JSON.stringify(payload),
    }),
};

function encodeURURIComponentSafe(s: string): string {
  return encodeURIComponent(s);
}

import type { SessionMeta } from "@tcer/ui";

type SessionIdentity = Pick<SessionMeta, "source" | "session_id" | "path">;

/** SQLite stores an entire source in one file. A path cannot identify a row. */
export function matchesSession(
  meta: SessionIdentity,
  source: string,
  id?: string | null,
  path?: string | null,
): boolean {
  if (meta.source !== source) return false;
  if (source === "t3" || source === "opencode") {
    return Boolean(id && meta.session_id === id);
  }
  if (id && meta.session_id && meta.session_id !== id) return false;
  if (path && meta.path) return meta.path === path;
  return Boolean(id && meta.session_id === id);
}

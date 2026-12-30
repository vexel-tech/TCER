import { useEffect, useRef, useState, type RefObject } from "react";
import type { AnalyzedProjectDto, ProjectRef } from "@tcer/ui";
import { desktopApi } from "./ipc";
import { sidebarSession, type SidebarSession } from "./sidebarSearch";

interface SearchScope {
  memberRefs: ProjectRef[];
  hasSessions: boolean;
}

// One pass per directory and time window, independent of individual keystrokes.
// Retain only searchable fields when the full workspace falls out of the LRU.
export function useSidebarSearchIndex<T extends SearchScope>(
  enabled: boolean,
  workspaces: T[],
  workspaceKeyFor: (ws: T) => string,
  cache: RefObject<Record<string, AnalyzedProjectDto>>,
  since: string,
  until: string,
) {
  const [index, setIndex] = useState<{
    scope: T[];
    keyFor: typeof workspaceKeyFor;
    rows: Map<string, SidebarSession[]>;
    pending: boolean;
    incomplete: boolean;
  } | null>(null);

  // Keep completed rows only for the current search. A live write invalidates
  // its own workspace key without starting another machine-wide pass.
  const complete = useRef(new Map<string, SidebarSession[]>());
  useEffect(() => {
    if (!enabled) {
      complete.current.clear();
      setIndex(null);
      return;
    }
    let cancelled = false;
    const rows = new Map<string, SidebarSession[]>();
    let incomplete = false;
    const scan = async () => {
      const keys = new Set<string>();
      const targets = workspaces.filter((ws) => {
        if (!ws.hasSessions) return false;
        const key = workspaceKeyFor(ws);
        keys.add(key);
        const loaded = cache.current[key];
        const cached = loaded
          ? loaded.sessions.map(({ report }) => sidebarSession(report))
          : complete.current.get(key);
        if (!cached) return true;
        rows.set(key, cached);
        complete.current.set(key, cached);
        return false;
      });
      for (const key of complete.current.keys()) {
        if (!keys.has(key)) complete.current.delete(key);
      }
      const publish = (pending: boolean) => setIndex({
        scope: workspaces, keyFor: workspaceKeyFor, rows: new Map(rows), pending, incomplete,
      });
      if (rows.size || !targets.length) publish(targets.length > 0);
      let lastPublish = performance.now();
      for (let i = 0; i < targets.length; i += 3) {
        if (cancelled) return;
        await Promise.all(targets.slice(i, i + 3).map(async (ws) => {
          const key = workspaceKeyFor(ws);
          const sessions: SidebarSession[] = [];
          let failed = false;
          for (const ref of ws.memberRefs) {
            if (cancelled) return;
            try {
              const result = await desktopApi.sidebarSessions(ref, since, until);
              for (const session of result) sessions.push(session);
            } catch {
              failed = true;
              incomplete = true;
            }
          }
          if (cancelled) return;
          if (!failed) complete.current.set(key, sessions);
          if (!failed || sessions.length) rows.set(key, sessions);
        }));
        if (cancelled) return;
        const pending = i + 3 < targets.length;
        if (!pending || performance.now() - lastPublish >= 100) {
          publish(pending);
          lastPublish = performance.now();
        }
      }
    };
    const timer = window.setTimeout(() => void scan(), 180);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [enabled, workspaces, workspaceKeyFor, cache, since, until]);

  if (!enabled || !workspaces.some((ws) => ws.hasSessions)) return null;
  return index?.scope === workspaces && index.keyFor === workspaceKeyFor
    ? index
    : { rows: null, pending: true, incomplete: false };
}

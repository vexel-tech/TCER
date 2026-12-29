export type QuickRange = "all" | "today" | "7d" | "30d";

export const DEFAULT_QUICK_RANGE: QuickRange = "today";

export function formatLocalIsoDate(d: Date): string {
  const yyyy = d.getFullYear();
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  return `${yyyy}-${mm}-${dd}`;
}

/** Keep the full local timestamp available even when the tree shows only a date. */
export function sidebarSessionTime(ms: number | null | undefined, today: string) {
  if (!ms || ms <= 0) return null;
  const date = new Date(ms);
  if (!Number.isFinite(date.getTime())) return null;
  const day = formatLocalIsoDate(date);
  const clock = `${String(date.getHours()).padStart(2, "0")}:${String(date.getMinutes()).padStart(2, "0")}`;
  return {
    label: day === today ? clock : day.slice(0, 4) === today.slice(0, 4) ? day.slice(5) : day,
    full: `${day} ${clock}`,
  };
}

export function shiftLocalIsoDate(isoDate: string, deltaDays: number): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(isoDate.trim());
  if (!m) {
    const fallback = new Date();
    fallback.setDate(fallback.getDate() + deltaDays);
    return formatLocalIsoDate(fallback);
  }
  const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]) + deltaDays);
  return formatLocalIsoDate(d);
}

/**
 * Compute inclusive `since` date (`YYYY-MM-DD`, local calendar) for a quick range
 * relative to `todayIso`. Both endpoints are inclusive, including today.
 */
export function sinceForQuickRange(
  range: QuickRange,
  todayIso: string,
): string {
  if (range === "all") return "";
  if (range === "today") return todayIso;
  if (range === "7d") return shiftLocalIsoDate(todayIso, -6);
  return shiftLocalIsoDate(todayIso, -29);
}

/**
 * Milliseconds from `now` until the next local calendar midnight plus a small
 * positive buffer so `new Date()` is guaranteed to be on the new calendar day.
 */
export function msUntilNextLocalMidnight(now: Date, bufferMs = 250): number {
  const nextMidnight = new Date(
    now.getFullYear(),
    now.getMonth(),
    now.getDate() + 1,
    0,
    0,
    0,
    0,
  );
  return Math.max(1000, nextMidnight.getTime() - now.getTime() + bufferMs);
}

export interface DirectoryEntrySignatureLike {
  project_ref: {
    source: string;
    config_root?: string | null;
    key: string;
  };
  has_sessions: boolean;
  approx_sessions?: number | null;
  latest_activity_ms?: number | null;
}

/**
 * Deterministic lightweight signature over a project directory list so live
 * background scans only trigger React state updates when projects or their
 * latest activity timestamps / session counts actually change.
 */
export function projectDirectorySignature(
  projects: readonly DirectoryEntrySignatureLike[],
): string {
  return projects
    .map(
      (p) =>
        `${p.project_ref.source}\x1f${p.project_ref.config_root ?? ""}\x1f${p.project_ref.key}\x1f${p.has_sessions ? 1 : 0}\x1f${p.approx_sessions ?? 0}\x1f${p.latest_activity_ms ?? 0}`,
    )
    .sort()
    .join("\n");
}

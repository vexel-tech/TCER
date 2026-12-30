import type { ProjectRef } from "@tcer/ui";

// A log append changes a directory timestamp, but does not change which
// files the next fingerprint describes. Keep the baseline in that case.
export function sameWatchTargets(previous: ProjectRef[], current: ProjectRef[]) {
  return previous === current || (previous.length === current.length && previous.every((ref, i) => {
    const other = current[i];
    return ref.source === other.source && ref.key === other.key && ref.path === other.path &&
      ref.config_root === other.config_root && ref.session_paths.length === other.session_paths.length &&
      ref.session_paths.every((path, j) => path === other.session_paths[j]);
  }));
}

// Use completion-relative delays so a slow scan cannot accumulate more work.
export function liveSyncDelay(quietChecks: number, focused: boolean, hasProject: boolean) {
  if (!focused) return { pollMs: 15_000, directoryMs: 60_000 };
  if (!hasProject) {
    const interval = quietChecks < 3 ? 5_000 : 15_000;
    return { pollMs: interval, directoryMs: interval };
  }
  if (quietChecks < 3) return { pollMs: 2_500, directoryMs: 10_000 };
  if (quietChecks < 7) return { pollMs: 5_000, directoryMs: 30_000 };
  return { pollMs: 10_000, directoryMs: 30_000 };
}

export type SyncResult = "changed" | "quiet" | "busy";

export function startLiveSync(
  hasProject: boolean,
  check: (refreshDirectory: boolean) => Promise<SyncResult>,
  resuming = false,
) {
  let timer: number | undefined;
  let stopped = false;
  let running = false;
  let focused = document.hasFocus();
  let resume = resuming;
  let quietChecks = 0;
  let lastDirectory = performance.now();

  function schedule(immediate = false) {
    window.clearTimeout(timer);
    if (stopped || running || document.hidden) return;
    const { pollMs, directoryMs } = liveSyncDelay(quietChecks, focused, hasProject);
    const remaining = lastDirectory + directoryMs - performance.now();
    const delay = remaining > 0 ? Math.min(pollMs, remaining) : pollMs;
    timer = window.setTimeout(tick, immediate ? 0 : Math.ceil(delay));
  }

  async function tick() {
    if (stopped || running || document.hidden) return;
    running = true;
    const { directoryMs } = liveSyncDelay(quietChecks, focused, hasProject);
    const due = resume || !hasProject || performance.now() - lastDirectory >= directoryMs;
    resume = false;
    try {
      const result = await check(due);
      if (result !== "busy") {
        if (due || result === "changed") lastDirectory = performance.now();
        quietChecks = result === "changed" ? 0 : quietChecks + 1;
      } else if (due) {
        lastDirectory = -Infinity;
      }
    } finally {
      running = false;
      schedule(resume);
    }
  }

  function onFocus() {
    focused = true;
    quietChecks = 0;
    resume = true;
    schedule(true);
  }

  function onBlur() {
    focused = false;
    schedule();
  }

  window.addEventListener("focus", onFocus);
  window.addEventListener("blur", onBlur);
  schedule(resuming || hasProject);
  return () => {
    stopped = true;
    window.clearTimeout(timer);
    window.removeEventListener("focus", onFocus);
    window.removeEventListener("blur", onBlur);
  };
}

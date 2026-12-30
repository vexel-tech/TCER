import assert from "node:assert/strict";
import { test } from "node:test";
import { liveSyncDelay, sameWatchTargets, startLiveSync } from "../src/liveSync.ts";

test("live monitoring backs off without losing a fast path for new or empty projects", () => {
  assert.equal(liveSyncDelay(0, true, true).pollMs, 2500);
  assert.equal(liveSyncDelay(3, true, true).pollMs, 5000);
  assert.equal(liveSyncDelay(40, true, true).pollMs, 10000);
  assert.equal(liveSyncDelay(0, true, false).pollMs, 5000);
  assert.deepEqual(liveSyncDelay(0, false, true), { pollMs: 15000, directoryMs: 60000 });
});

test("a slow check cannot overlap the next one, and focus requests a directory refresh", async (t) => {
  const clock = new EventTarget();
  const timers = new Map();
  let id = 0;
  clock.setTimeout = (fn, ms) => {
    timers.set(++id, { fn, ms });
    return id;
  };
  clock.clearTimeout = (key) => timers.delete(key);
  globalThis.window = clock;
  globalThis.document = { hasFocus: () => true, hidden: false };
  t.after(() => {
    delete globalThis.window;
    delete globalThis.document;
  });
  const runNext = (delay) => {
    assert.equal(timers.size, 1);
    const [key, timer] = [...timers][0];
    assert.equal(timer.ms, delay);
    timers.delete(key);
    return timer.fn();
  };
  const checks = [];
  let finish;
  const stop = startLiveSync(true, async (due) => {
    checks.push(due);
    if (checks.length === 1) return new Promise((resolve) => { finish = resolve; });
    return "changed";
  });
  const running = runNext(0);
  clock.dispatchEvent(new Event("focus"));
  clock.dispatchEvent(new Event("focus"));
  assert.equal(timers.size, 0);
  finish("quiet");
  await running;
  await runNext(0);
  await runNext(2500);
  clock.dispatchEvent(new Event("blur"));
  await runNext(15000);
  assert.deepEqual(checks, [false, true, false, false]);
  stop();
  clock.dispatchEvent(new Event("focus"));
  assert.equal(timers.size, 0);

  const restored = startLiveSync(false, async (due) => {
    assert.equal(due, true);
    return "quiet";
  }, true);
  await runNext(0);
  document.hidden = true;
  await runNext(5000);
  assert.equal(timers.size, 0);
  restored();
});

test("directory refresh preserves the live baseline for appends but not new watch targets", () => {
  const project = { source: "claude", key: "demo", path: "/logs", session_paths: [] };
  assert.ok(sameWatchTargets([project], [{ ...project, latest_activity_ms: 1234 }]));
  assert.ok(!sameWatchTargets([project], [{ ...project, path: "/other" }]));
  const db = { ...project, source: "antigravity", session_paths: ["a.db"] };
  assert.ok(!sameWatchTargets([db], [{ ...db, session_paths: ["b.db"] }]));
  assert.ok(!sameWatchTargets([db], [{ ...db, session_paths: ["a.db", "b.db"] }]));
});

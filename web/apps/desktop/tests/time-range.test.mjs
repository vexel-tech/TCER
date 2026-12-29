import assert from "node:assert/strict";
import { test } from "node:test";
import {
  DEFAULT_QUICK_RANGE,
  formatLocalIsoDate,
  msUntilNextLocalMidnight,
  projectDirectorySignature,
  shiftLocalIsoDate,
  sinceForQuickRange,
} from "../src/timeRange.ts";

test("default quick range is today and inclusive windows roll across month/year boundaries", () => {
  assert.equal(DEFAULT_QUICK_RANGE, "today");
  assert.equal(sinceForQuickRange("all", "2026-12-29"), "");
  assert.equal(sinceForQuickRange("today", "2026-12-29"), "2026-12-29");
  assert.equal(sinceForQuickRange("7d", "2026-12-29"), "2026-12-23");
  assert.equal(sinceForQuickRange("30d", "2026-12-29"), "2026-11-30");

  // Crossing midnight into next year shifts today/7d/30d seamlessly
  assert.equal(sinceForQuickRange("today", "2027-01-01"), "2027-01-01");
  assert.equal(sinceForQuickRange("7d", "2027-01-01"), "2026-12-26");
  assert.equal(sinceForQuickRange("30d", "2027-01-01"), "2026-12-03");

  // Leap-year boundary
  assert.equal(shiftLocalIsoDate("2028-03-01", -1), "2028-02-29");
  assert.equal(formatLocalIsoDate(new Date(2026, 11, 29, 23, 59, 59)), "2026-12-29");
});

test("msUntilNextLocalMidnight targets local 00:00 plus safety buffer", () => {
  const beforeMidnight = new Date(2026, 11, 29, 23, 59, 55, 0);
  assert.equal(msUntilNextLocalMidnight(beforeMidnight, 250), 5250);

  const justAfterMidnight = new Date(2026, 11, 30, 0, 0, 1, 0);
  const fullDayMinus1s = 24 * 60 * 60 * 1000 - 1000 + 250;
  assert.equal(msUntilNextLocalMidnight(justAfterMidnight, 250), fullDayMinus1s);
});

test("projectDirectorySignature detects new sessions/projects regardless of order", () => {
  const a = {
    project_ref: { source: "codex", key: "proj-a" },
    has_sessions: true,
    approx_sessions: 3,
    latest_activity_ms: 1700000000000,
  };
  const b = {
    project_ref: { source: "claude", key: "proj-b" },
    has_sessions: true,
    approx_sessions: 1,
    latest_activity_ms: 1700000005000,
  };
  assert.equal(
    projectDirectorySignature([a, b]),
    projectDirectorySignature([b, a]),
  );
  assert.notEqual(
    projectDirectorySignature([a, b]),
    projectDirectorySignature([a, { ...b, latest_activity_ms: 1700000099000 }]),
  );
});

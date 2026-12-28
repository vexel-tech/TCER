import assert from "node:assert/strict";
import { test } from "node:test";
import { matchesSession } from "../src/sessionNavigation.ts";
import { meteredText, netLinesText } from "../../../packages/ui/src/summaryValues.ts";

for (const source of ["t3", "opencode"]) {
  test(`${source} keeps the selected row after refresh and reordering`, () => {
    const rows = ["a", "b", "c"].map((session_id) => ({
      source, session_id, path: "shared.sqlite",
    }));
    const selected = (row) => matchesSession(row, source, "c", "shared.sqlite");
    assert.equal(rows.findIndex(selected), 2);
    assert.equal([rows[1], rows[2], rows[0]].findIndex(selected), 1);
    assert.equal(rows.slice(0, 2).findIndex(selected), -1);
    assert.equal(matchesSession(rows[0], source, null, rows[0].path), false);
  });
}

test("file matches respect source, id and custom config roots", () => {
  const row = { source: "claude", session_id: "x", path: "/one/x.jsonl" };
  assert.equal(matchesSession(row, "claude", "x", "/two/x.jsonl"), false);
  assert.equal(matchesSession(row, "codex", "x", row.path), false);
  assert.equal(matchesSession(row, "claude", "y", row.path), false);
  assert.equal(matchesSession(row, "claude", "x"), true);
  assert.equal(matchesSession(row, "claude", null, row.path), true);
});

test("summary surfaces keep Rust labels, precision and measurement bounds", () => {
  const summary = {
    display_values: { cost: "$0.0003", total_tokens: "1,234", net_loc: "-" },
    metering_badge: { kind: "unmetered" },
  };
  assert.equal(meteredText(summary, "cost"), "不适用");
  assert.equal(meteredText(summary, "total_tokens"), "不适用");
  assert.equal(netLinesText(summary), "-");
  summary.metering_badge.kind = "lower_bound";
  assert.equal(meteredText(summary, "cost"), "≥ $0.0003");
  assert.equal(meteredText(summary, "total_tokens"), "≥ 1,234");
  summary.metering_badge.kind = "exact";
  assert.equal(meteredText(summary, "cost"), "$0.0003");
  summary.display_values.net_loc = "-123";
  assert.equal(netLinesText(summary), "-123 行");
});

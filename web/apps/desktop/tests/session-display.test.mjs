import assert from "node:assert/strict";
import { test } from "node:test";
import { matchesSession } from "../src/sessionNavigation.ts";
import { isClaudeCommandOnly, meteredText, netLinesText, overviewModelIds } from "../../../packages/ui/src/summaryValues.ts";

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

test("only confirmed command-only Claude sessions get the local command label", () => {
  const usage = { slash_command_count: 1, user_msgs: 0, assistant_msgs: 0, empty_usage_skipped: 0 };
  const sample = (change = {}, total = 0, source = "claude") => ({
    report: { meta: { source }, usage: { ...usage, ...change } },
    raw_values: { total_tokens: total },
  });
  assert.ok(isClaudeCommandOnly(sample()));
  assert.ok(!isClaudeCommandOnly(sample({ assistant_msgs: 1 })));
  assert.ok(!isClaudeCommandOnly(sample({ user_msgs: 1 })));
  assert.ok(!isClaudeCommandOnly(sample({ empty_usage_skipped: 1 })));
  assert.ok(!isClaudeCommandOnly(sample({}, null)));
  assert.ok(!isClaudeCommandOnly(sample({}, 0, "t3")));
});

test("overview model names follow the selected scope, including names without usage", () => {
  const makeSession = (models, per_model = {}) => ({ report: { usage: { models, per_model } } });
  const one = makeSession(["a"], { a: {} });
  const mixed = makeSession(["b", "a"], { b: {}, c: {} });
  assert.deepEqual(overviewModelIds([one]), ["a"]);
  assert.deepEqual(overviewModelIds([one, mixed]), ["a", "b", "c"]);
  assert.deepEqual(overviewModelIds([makeSession(["d"])]), ["d"]);
  assert.deepEqual(overviewModelIds([makeSession(["", "<synthetic>"])]), []);
  assert.deepEqual(overviewModelIds([]), []);
});

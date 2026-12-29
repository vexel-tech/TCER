import assert from "node:assert/strict";
import { test } from "node:test";
import { searchTerms, sidebarSession, workspaceMatcher } from "../src/sidebarSearch.ts";

const entry = (source, source_label, path = null) => ({
  project_ref: { source, key: "demo", display_name: "Demo", cwd: "C:\\dev\\Demo", path },
  source_label,
});
const ws = {
  baseName: "Demo",
  parentHint: "dev",
  memberEntries: [entry("claude", "Claude Code"), entry("codex", "Codex")],
};
const claude = {
  meta: { source: "claude", title: "检查 搜索框", session_id: "ABC-42def", path: "a.jsonl" },
  models: ["claude-sonnet-4-6"],
  units: [],
};
const codex = {
  meta: { source: "codex", title: "代码审查", session_id: "xyz-888", path: "b.jsonl" },
  models: ["gpt-5"],
  units: [],
};
const matches = (query, row, workspace = ws) =>
  workspaceMatcher(workspace, searchTerms(query)).matches(row);

test("project names and paths retain sessions, including after opening a cold hit", () => {
  const loaded = sidebarSession({ meta: claude.meta, usage: { models: claude.models } });
  for (const row of [claude, loaded, codex]) {
    assert.ok(matches(" DEMO ", row));
    assert.ok(matches("c:/DEV/demo", row));
    assert.ok(matches("C:\\dev\\Demo", row));
  }
});

test("combine partial or full session IDs with project, title, source and model", () => {
  assert.ok(matches("abc-42DEF", claude));
  assert.ok(matches("  DEMO  ClaudeCode 搜索 42d Sonnet 4.6 ", claude));
  assert.ok(matches("Claude Code", claude));
  assert.ok(matches("CODEX 审查", codex));
  assert.ok(!matches("Codex 搜索", claude));
  assert.ok(!matches("Codex 搜索", codex));
  assert.ok(!matches("claudecode", codex));
});

test("custom Claude roots do not leak across rows in one workspace", () => {
  const first = entry("claude", "Claude Code", "C:\\one\\demo");
  const second = entry("claude", "Claude Code", "C:\\two\\demo");
  second.icon_key = "ccswitch";
  const workspace = { ...ws, memberEntries: [first, second] };
  const row = (path) => ({ ...claude, meta: { ...claude.meta, path } });
  assert.ok(matches("ccswitch", row("C:/two/demo/x.jsonl"), workspace));
  assert.ok(!matches("ccswitch", row("C:/one/demo/x.jsonl"), workspace));
});

test("T3 task metadata and native references resolve to their root session", () => {
  const workspace = { ...ws, memberEntries: [entry("t3", "T3 Code")] };
  const row = {
    meta: { source: "t3", title: "根任务", session_id: "root" },
    models: [],
    units: [{ title: "子任务", provider_key: "codex", native_ref: { native_id: "linked-id" } }],
  };
  assert.ok(matches("t3code 子任务 linked-id codex", row, workspace));
});

test("search resolves paths and the same per-model names shown in overview", () => {
  const row = sidebarSession({
    meta: { ...claude.meta, path: "C:/transcripts/archived/session-123.jsonl" },
    usage: { models: [], per_model: { "claude-opus-4-6": {} } },
  });
  assert.ok(matches("C:/transcripts/archived/session-123 Opus 4.6", row));
  assert.ok(!matches("Opus 4.6", codex));
});

test("a delegated task can match its driver even with a custom provider label", () => {
  const workspace = { ...ws, memberEntries: [entry("t3", "T3 Code")] };
  const row = {
    meta: { source: "t3", title: "根任务", session_id: "root" },
    models: [],
    units: [{ driver: "claude", provider_key: "custom", title: "验证筛选" }],
  };
  assert.ok(matches("claude 验证筛选", row, workspace));
});

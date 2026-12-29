import assert from "node:assert/strict";
import { test } from "node:test";
import { buildWorkspaceDisambigHints } from "../src/projectDisplay.ts";

test("disambiguates shallow trunk vs nested worktree workspaces universally without hardcoding", () => {
  const hints = buildWorkspaceDisambigHints([
    {
      id: "main",
      baseName: "client",
      parentHint: "trunk",
      cwd: "C:\\acme\\trunk\\client",
    },
    {
      id: "copy",
      baseName: "client",
      parentHint: "trunk",
      cwd: "C:\\Users\\dev\\AppData\\Roaming\\worktree-mgr\\workspaces\\acme\\trunk\\client",
    },
  ]);
  assert.equal(hints.get("main"), "acme/trunk");
  assert.equal(hints.get("copy"), "workspaces");
  for (const val of hints.values()) {
    assert.doesNotMatch(val, /^[a-zA-Z]:$/);
  }
});

test("uses meaningful ancestor folders when two duplicate projects sit in different roots", () => {
  const hints = buildWorkspaceDisambigHints([
    {
      id: "gh",
      baseName: "TCER",
      parentHint: "GitHub",
      cwd: "C:\\GitHub\\TCER",
    },
    {
      id: "dt",
      baseName: "TCER",
      parentHint: "dev-tools",
      cwd: "C:\\dev-tools\\TCER",
    },
  ]);
  assert.equal(hints.get("gh"), "GitHub");
  assert.equal(hints.get("dt"), "dev-tools");
});

test("strips full common suffix and expands depth when differing folders collide", () => {
  const two = buildWorkspaceDisambigHints([
    {
      id: "a",
      baseName: "client",
      parentHint: "trunk",
      cwd: "C:\\alpha\\workspaces\\acme\\trunk\\client",
    },
    {
      id: "b",
      baseName: "client",
      parentHint: "trunk",
      cwd: "C:\\beta\\workspaces\\acme\\trunk\\client",
    },
  ]);
  assert.equal(two.get("a"), "alpha");
  assert.equal(two.get("b"), "beta");

  const three = buildWorkspaceDisambigHints([
    {
      id: "root",
      baseName: "client",
      parentHint: "trunk",
      cwd: "C:\\acme\\trunk\\client",
    },
    {
      id: "a",
      baseName: "client",
      parentHint: "trunk",
      cwd: "C:\\alpha\\workspaces\\acme\\trunk\\client",
    },
    {
      id: "b",
      baseName: "client",
      parentHint: "trunk",
      cwd: "C:\\beta\\workspaces\\acme\\trunk\\client",
    },
  ]);
  assert.equal(three.get("root"), "acme/trunk");
  assert.equal(three.get("a"), "alpha/workspaces");
  assert.equal(three.get("b"), "beta/workspaces");
});

test("never emits a bare drive letter even for shallow root paths", () => {
  const hints = buildWorkspaceDisambigHints([
    {
      id: "a",
      baseName: "app",
      parentHint: "C:",
      cwd: "C:\\app",
      sourceLabels: ["Codex"],
    },
    {
      id: "b",
      baseName: "app",
      parentHint: "D:",
      cwd: "D:\\app",
      sourceLabels: ["Claude Code"],
    },
  ]);
  for (const val of hints.values()) {
    assert.doesNotMatch(val, /^[a-zA-Z]:$/);
  }
});

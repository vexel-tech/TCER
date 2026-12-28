import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import ts from "typescript";

// Compile the actual shared TSX entry in memory, without a dev server.
const charts = new URL("../../../packages/ui/src/TelemetryCharts.tsx", import.meta.url);
const hooks = registerHooks({
  resolve(specifier, context, next) {
    if (context.parentURL === charts.href && specifier === "./summaryValues") {
      return next("./summaryValues.ts", context);
    }
    return next(specifier, context);
  },
  load(url, context, next) {
    if (url !== charts.href) return next(url, context);
    const { outputText } = ts.transpileModule(readFileSync(charts, "utf8"), {
      compilerOptions: { module: ts.ModuleKind.ESNext, jsx: ts.JsxEmit.ReactJSX, target: ts.ScriptTarget.ES2023 },
    });
    return { format: "module", source: outputText, shortCircuit: true };
  },
});
const { PulseOutlierStrip, TurnTimelineChart } = await import(charts.href);
hooks.deregister();

test("large turn charts retain the last turn and bound SVG element count", () => {
  const turns = Array.from({ length: 5000 }, (_, turn) => ({
    turn, input_tokens: 100, cache_read: 20, cache_write: 10, output_tokens: 8,
    errors: turn === 4999 ? 1 : 0,
  }));
  const svg = renderToStaticMarkup(React.createElement(TurnTimelineChart, { turns }));
  assert.match(svg, /#5000/);
  assert.match(svg, /M4999\.5 /);
  assert.ok(svg.split("<rect").length < 100);
});

test("a 200k-bucket pulse keeps isolated spikes without argument overflow", () => {
  const buckets = Array(200000).fill({ value: 0, count: 0 });
  buckets[199999] = { value: 123, count: 1, hasAnomaly: true };
  const html = renderToStaticMarkup(React.createElement(PulseOutlierStrip, {
    buckets, modes: [], activeMode: "cost", selectedRange: null,
  }));
  assert.match(html, /M199999\.5 100V0/);
  assert.ok(html.length < 10000);
});

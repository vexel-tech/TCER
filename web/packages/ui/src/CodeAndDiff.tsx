import React, { useMemo } from "react";
import { CopyButton } from "./primitives";
import type { DiffLine } from "./types";

/**
 * Parse raw unified diff text on the client when `DiffLine[]` wasn't pre-supplied.
 */
export function parseUnifiedDiffClient(raw: string): DiffLine[] {
  const lines = raw.replace(/\r\n/g, "\n").split("\n");
  const out: DiffLine[] = [];
  let oldNo = 0;
  let newNo = 0;
  let inHunk = false;

  for (const ln of lines) {
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(ln);
    if (hunk) {
      oldNo = Number(hunk[1]);
      newNo = Number(hunk[2]);
      inHunk = true;
      out.push({ kind: "hunk", old_lineno: null, new_lineno: null, text: ln });
      continue;
    }
    if (!inHunk) {
      if (
        ln.startsWith("---") ||
        ln.startsWith("+++") ||
        ln.startsWith("diff ") ||
        ln.startsWith("index ")
      ) {
        out.push({ kind: "meta", old_lineno: null, new_lineno: null, text: ln });
        continue;
      }
    }
    if (inHunk && ln.startsWith("+") && !ln.startsWith("+++")) {
      out.push({
        kind: "add",
        old_lineno: null,
        new_lineno: newNo++,
        text: ln.slice(1),
      });
    } else if (inHunk && ln.startsWith("-") && !ln.startsWith("---")) {
      out.push({
        kind: "del",
        old_lineno: oldNo++,
        new_lineno: null,
        text: ln.slice(1),
      });
    } else {
      const content = inHunk && ln.startsWith(" ") ? ln.slice(1) : ln;
      out.push({
        kind: "ctx",
        old_lineno: inHunk ? oldNo++ : null,
        new_lineno: inHunk ? newNo++ : null,
        text: content,
      });
    }
  }
  return out;
}

export function DiffViewer({
  title,
  lines,
  rawDiff,
  newCode,
}: {
  title?: string;
  lines?: DiffLine[];
  rawDiff?: string;
  newCode?: string;
}) {
  const parsed = useMemo(() => {
    if (lines && lines.length > 0) return lines;
    if (rawDiff) return parseUnifiedDiffClient(rawDiff);
    return [];
  }, [lines, rawDiff]);

  const extractedNew = useMemo(() => {
    if (newCode !== undefined) return newCode;
    return parsed
      .filter((l) => l.kind === "add" || l.kind === "ctx")
      .map((l) => l.text)
      .join("\n");
  }, [parsed, newCode]);

  const stats = useMemo(() => {
    let added = 0;
    let deleted = 0;
    for (const l of parsed) {
      if (l.kind === "add") added++;
      if (l.kind === "del") deleted++;
    }
    return { added, deleted };
  }, [parsed]);

  return (
    <div className="diff-box">
      <div className="diff-toolbar">
        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
          {title && <span className="tcer-mono">{title}</span>}
          <span className="tcer-num" style={{ color: "#86efac" }}>
            +{stats.added}
          </span>
          <span className="tcer-num" style={{ color: "#fca5a5" }}>
            -{stats.deleted}
          </span>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          {extractedNew && (
            <CopyButton text={extractedNew} label="复制新代码" className="btn btn-sm" />
          )}
          {rawDiff && (
            <CopyButton text={rawDiff} label="复制补丁" className="btn btn-sm" />
          )}
        </div>
      </div>
      <div className="diff-scroll">
        {parsed.map((ln, idx) => {
          const rowClass =
            ln.kind === "add"
              ? "diff-row diff-row-add"
              : ln.kind === "del"
                ? "diff-row diff-row-del"
                : ln.kind === "hunk"
                  ? "diff-row diff-row-hunk"
                  : "diff-row";
          const prefix =
            ln.kind === "add" ? "+" : ln.kind === "del" ? "-" : " ";
          return (
            <div key={idx} className={rowClass}>
              <span className="tcer-gutter">{ln.old_lineno ?? ""}</span>
              <span className="tcer-gutter">{ln.new_lineno ?? ""}</span>
              <span
                className="tcer-gutter"
                style={{ minWidth: 18, paddingRight: 4, textAlign: "center" }}
              >
                {ln.kind === "hunk" || ln.kind === "meta" ? "" : prefix}
              </span>
              <span className="diff-code">{ln.text}</span>
            </div>
          );
        })}
      </div>
    </div>
  );
}

export function CodeBlock({
  title,
  code,
  maxHeight = 420,
}: {
  title?: string;
  code: string;
  maxHeight?: number;
}) {
  const lines = useMemo(() => code.replace(/\r\n/g, "\n").split("\n"), [code]);
  return (
    <div className="diff-box">
      <div className="diff-toolbar">
        <span>{title || `${lines.length} 行`}</span>
        <CopyButton text={code} label="复制全文" className="btn btn-sm" />
      </div>
      <div className="diff-scroll" style={{ maxHeight, padding: "6px 0" }}>
        {lines.map((ln, idx) => (
          <div key={idx} className="diff-row">
            <span className="tcer-gutter">{idx + 1}</span>
            <span className="diff-code">{ln}</span>
          </div>
        ))}
      </div>
    </div>
  );
}

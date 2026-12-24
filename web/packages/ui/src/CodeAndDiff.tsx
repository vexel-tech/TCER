import React, { useMemo } from "react";
import { CopyButton } from "./primitives";
import type { DiffLine } from "./types";

function diffKind(ln: DiffLine): string {
  const k = ln.type || ln.line_type || ln.kind || "context";
  return k === "ctx" ? "context" : k;
}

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
      out.push({ type: "hunk", old_no: null, new_no: null, text: ln });
      continue;
    }
    if (!inHunk) {
      if (
        ln.startsWith("---") ||
        ln.startsWith("+++") ||
        ln.startsWith("diff ") ||
        ln.startsWith("index ")
      ) {
        out.push({ type: "meta", old_no: null, new_no: null, text: ln });
        continue;
      }
    }
    if (ln.startsWith("+") && !ln.startsWith("+++")) {
      out.push({
        type: "add",
        old_no: null,
        new_no: inHunk ? newNo++ : null,
        text: ln.slice(1),
      });
    } else if (ln.startsWith("-") && !ln.startsWith("---")) {
      out.push({
        type: "del",
        old_no: inHunk ? oldNo++ : null,
        new_no: null,
        text: ln.slice(1),
      });
    } else {
      const content = inHunk && ln.startsWith(" ") ? ln.slice(1) : ln;
      out.push({
        type: "context",
        old_no: inHunk ? oldNo++ : null,
        new_no: inHunk ? newNo++ : null,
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
    if (newCode !== undefined && newCode.length > 0) return newCode;
    return parsed
      .filter((l) => {
        const k = diffKind(l);
        return k === "add" || k === "context";
      })
      .map((l) => l.text)
      .join("\n");
  }, [parsed, newCode]);

  const stats = useMemo(() => {
    let added = 0;
    let deleted = 0;
    for (const l of parsed) {
      const k = diffKind(l);
      if (k === "add") added++;
      if (k === "del") deleted++;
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
          const k = diffKind(ln);
          if (k === "gap") {
            return (
              <div key={idx} className="diff-row diff-row-hunk">
                <span className="tcer-gutter">⋯</span>
                <span className="tcer-gutter">⋯</span>
                <span className="tcer-gutter" style={{ minWidth: 18 }} />
                <span className="diff-code">⋯</span>
              </div>
            );
          }
          if (k === "file") {
            return (
              <div key={idx} className="diff-row diff-row-hunk">
                <span className="tcer-gutter" />
                <span className="tcer-gutter" />
                <span className="tcer-gutter" style={{ minWidth: 18 }} />
                <span className="diff-code">{ln.path || ln.text}</span>
              </div>
            );
          }
          const oldNo = ln.old_no ?? ln.old_lineno ?? "";
          const newNo = ln.new_no ?? ln.new_lineno ?? "";
          const rowClass =
            k === "add"
              ? "diff-row diff-row-add"
              : k === "del"
                ? "diff-row diff-row-del"
                : k === "hunk"
                  ? "diff-row diff-row-hunk"
                  : "diff-row";
          const prefix = k === "add" ? "+" : k === "del" ? "-" : " ";
          return (
            <div key={idx} className={rowClass}>
              <span className="tcer-gutter">{oldNo}</span>
              <span className="tcer-gutter">{newNo}</span>
              <span
                className="tcer-gutter"
                style={{ minWidth: 18, paddingRight: 4, textAlign: "center" }}
              >
                {k === "hunk" || k === "meta" ? "" : prefix}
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
  const lines = useMemo(() => (code || "").replace(/\r\n/g, "\n").split("\n"), [code]);
  return (
    <div className="diff-box">
      <div className="diff-toolbar">
        <span>{title || `${lines.length} 行`}</span>
        <CopyButton text={code || ""} label="复制全文" className="btn btn-sm" />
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

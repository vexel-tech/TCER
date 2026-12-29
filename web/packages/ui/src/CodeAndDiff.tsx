import { useMemo, useState } from "react";
import { FileCode2, Terminal, WrapText } from "lucide-react";
import { CopyButton } from "./primitives";
import type { DiffLine } from "./types";

function diffKind(ln: DiffLine): string {
  const k = ln.type || ln.line_type || ln.kind || "context";
  return k === "ctx" ? "context" : k;
}

interface IntraLineParts {
  prefix: string;
  changed: string;
  suffix: string;
}

/**
 * Computes longest-common-prefix & longest-common-suffix intra-line diff slices
 * for paired `-` and `+` lines so fine-grained token/identifier edits pop visually.
 */
function computeIntraLinePair(
  oldText: string,
  newText: string,
): [IntraLineParts, IntraLineParts] | null {
  if (!oldText || !newText || oldText === newText) return null;
  if (oldText.length > 600 || newText.length > 600) return null;

  const minLen = Math.min(oldText.length, newText.length);
  let p = 0;
  while (p < minLen && oldText.charCodeAt(p) === newText.charCodeAt(p)) {
    p++;
  }

  let s = 0;
  while (
    s < minLen - p &&
    oldText.charCodeAt(oldText.length - 1 - s) ===
      newText.charCodeAt(newText.length - 1 - s)
  ) {
    s++;
  }

  // Snap inward to identifier boundaries so partial token splits ("MIS"+"SING" vs "FI"+"XED") stay whole words
  const isWordChar = (ch: string) => /[A-Za-z0-9_$]/.test(ch);
  while (
    p > 0 &&
    isWordChar(oldText[p - 1]) &&
    ((p < oldText.length && isWordChar(oldText[p])) ||
      (p < newText.length && isWordChar(newText[p])))
  ) {
    p--;
  }
  while (
    s > 0 &&
    isWordChar(oldText[oldText.length - s]) &&
    ((oldText.length - s - 1 >= p && isWordChar(oldText[oldText.length - s - 1])) ||
      (newText.length - s - 1 >= p && isWordChar(newText[newText.length - s - 1])))
  ) {
    s--;
  }

  const shared = p + s;
  const maxLen = Math.max(oldText.length, newText.length);
  if (shared < 3 || shared / maxLen < 0.2) {
    return null;
  }

  return [
    {
      prefix: oldText.slice(0, p),
      changed: oldText.slice(p, oldText.length - s),
      suffix: s > 0 ? oldText.slice(oldText.length - s) : "",
    },
    {
      prefix: newText.slice(0, p),
      changed: newText.slice(p, newText.length - s),
      suffix: s > 0 ? newText.slice(newText.length - s) : "",
    },
  ];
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
  const [expandedGaps, setExpandedGaps] = useState<Record<number, boolean>>({});
  const [wrap, setWrap] = useState(false);

  const { parsed, showOldCol, showNewCol } = useMemo(() => {
    const raw =
      lines && lines.length > 0
        ? lines
        : rawDiff
          ? parseUnifiedDiffClient(rawDiff)
          : [];
    if (raw.length === 0) {
      return { parsed: [] as DiffLine[], showOldCol: false, showNewCol: false };
    }
    const anyExplicitNo = raw.some(
      (ln) =>
        (ln.old_no !== null && ln.old_no !== undefined) ||
        (ln.new_no !== null && ln.new_no !== undefined) ||
        (ln.old_lineno !== null && ln.old_lineno !== undefined) ||
        (ln.new_lineno !== null && ln.new_lineno !== undefined),
    );
    let norm = raw;
    if (!anyExplicitNo) {
      let o = 0;
      let n = 0;
      norm = raw.map((ln) => {
        const k = diffKind(ln);
        if (k === "add") {
          n += 1;
          return { ...ln, old_no: null, new_no: n };
        }
        if (k === "del") {
          o += 1;
          return { ...ln, old_no: o, new_no: null };
        }
        if (k === "context") {
          o += 1;
          n += 1;
          return { ...ln, old_no: o, new_no: n };
        }
        return ln;
      });
    }
    const hasOld = norm.some(
      (ln) =>
        diffKind(ln) === "del" ||
        (ln.old_no !== null && ln.old_no !== undefined) ||
        (ln.old_lineno !== null && ln.old_lineno !== undefined),
    );
    const hasNew = norm.some(
      (ln) =>
        diffKind(ln) === "add" ||
        (ln.new_no !== null && ln.new_no !== undefined) ||
        (ln.new_lineno !== null && ln.new_lineno !== undefined),
    );
    return { parsed: norm, showOldCol: hasOld, showNewCol: hasNew };
  }, [lines, rawDiff]);

  // Precompute intra-line word/token highlights for adjacent del -> add blocks
  const intraMap = useMemo(() => {
    const map = new Map<number, IntraLineParts>();
    let i = 0;
    while (i < parsed.length) {
      if (diffKind(parsed[i]) !== "del") {
        i++;
        continue;
      }
      const delStart = i;
      while (i < parsed.length && diffKind(parsed[i]) === "del") i++;
      const delEnd = i;
      const addStart = i;
      while (i < parsed.length && diffKind(parsed[i]) === "add") i++;
      const addEnd = i;

      const delCount = delEnd - delStart;
      const addCount = addEnd - addStart;
      if (delCount > 0 && delCount === addCount && delCount <= 16) {
        for (let k = 0; k < delCount; k++) {
          const pair = computeIntraLinePair(
            parsed[delStart + k].text,
            parsed[addStart + k].text,
          );
          if (pair) {
            map.set(delStart + k, pair[0]);
            map.set(addStart + k, pair[1]);
          }
        }
      }
    }
    return map;
  }, [parsed]);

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

  // Group long unchanged context streaks (> 14 lines) AND huge pure-addition Write blocks (> 42 lines) into collapsible folds
  const renderItems = useMemo(() => {
    const out: (
      | { kind: "line"; idx: number; ln: DiffLine }
      | {
          kind: "fold";
          startIdx: number;
          count: number;
          label: string;
        }
    )[] = [];
    let i = 0;
    while (i < parsed.length) {
      const k0 = diffKind(parsed[i]);
      if (k0 === "context") {
        const runStart = i;
        while (i < parsed.length && diffKind(parsed[i]) === "context") {
          i++;
        }
        const runLen = i - runStart;
        if (runLen > 14 && !expandedGaps[runStart]) {
          for (let j = runStart; j < runStart + 3; j++) {
            out.push({ kind: "line", idx: j, ln: parsed[j] });
          }
          out.push({
            kind: "fold",
            startIdx: runStart,
            count: runLen - 6,
            label: `展开中间 ${runLen - 6} 行未改动上下文`,
          });
          for (let j = i - 3; j < i; j++) {
            out.push({ kind: "line", idx: j, ln: parsed[j] });
          }
          continue;
        }
        for (let j = runStart; j < i; j++) {
          out.push({ kind: "line", idx: j, ln: parsed[j] });
        }
        continue;
      }

      if (k0 === "add" && !showOldCol) {
        const runStart = i;
        while (i < parsed.length && diffKind(parsed[i]) === "add") {
          i++;
        }
        const runLen = i - runStart;
        if (runLen > 42 && !expandedGaps[runStart]) {
          for (let j = runStart; j < runStart + 26; j++) {
            out.push({ kind: "line", idx: j, ln: parsed[j] });
          }
          out.push({
            kind: "fold",
            startIdx: runStart,
            count: runLen - 26,
            label: `已折叠剩余 ${runLen - 26} 行新增代码，点击展开完整文件`,
          });
          continue;
        }
        for (let j = runStart; j < i; j++) {
          out.push({ kind: "line", idx: j, ln: parsed[j] });
        }
        continue;
      }

      out.push({ kind: "line", idx: i, ln: parsed[i] });
      i++;
    }
    return out;
  }, [parsed, expandedGaps, showOldCol]);

  return (
    <div className="diff-box">
      <div className="diff-toolbar">
        <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
          <FileCode2 size={13} style={{ color: "var(--fg-muted)", flexShrink: 0 }} />
          {title && (
            <span
              className="tcer-mono"
              style={{
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
              title={title}
            >
              {title}
            </span>
          )}
          <span className="tcer-num" style={{ color: "#86efac", fontWeight: 600 }}>
            +{stats.added}
          </span>
          {stats.deleted > 0 && (
            <span className="tcer-num" style={{ color: "#fca5a5", fontWeight: 600 }}>
              -{stats.deleted}
            </span>
          )}
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
          <button
            type="button"
            className={`btn btn-xs ${wrap ? "active" : ""}`.trim()}
            aria-pressed={wrap}
            title={wrap ? "关闭自动折行" : "开启自动折行"}
            onClick={() => setWrap((v) => !v)}
          >
            <WrapText size={12} />
            <span>自动折行</span>
          </button>
          {extractedNew && (
            <CopyButton text={extractedNew} label="复制新代码" className="btn btn-sm" />
          )}
          {rawDiff && (
            <CopyButton text={rawDiff} label="复制补丁" className="btn btn-sm" />
          )}
        </div>
      </div>
      <div className={`diff-scroll ${wrap ? "diff-wrap" : ""}`.trim()}>
        {renderItems.map((item) => {
          if (item.kind === "fold") {
            return (
              <div
                key={`fold-${item.startIdx}`}
                className="diff-fold-banner"
                role="button"
                tabIndex={0}
                onClick={() =>
                  setExpandedGaps((prev) => ({ ...prev, [item.startIdx]: true }))
                }
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    setExpandedGaps((prev) => ({ ...prev, [item.startIdx]: true }));
                  }
                }}
              >
                {item.label}
              </div>
            );
          }

          const { idx, ln } = item;
          const k = diffKind(ln);
          if (k === "gap") {
            return (
              <div key={idx} className="diff-row diff-row-hunk">
                {showOldCol && <span className="tcer-gutter tcer-gutter-num">⋯</span>}
                {showNewCol && <span className="tcer-gutter tcer-gutter-num">⋯</span>}
                <span className="tcer-gutter tcer-gutter-sign" />
                <span className="diff-code">⋯</span>
              </div>
            );
          }
          if (k === "file") {
            return (
              <div key={idx} className="diff-row diff-row-hunk">
                {showOldCol && <span className="tcer-gutter tcer-gutter-num" />}
                {showNewCol && <span className="tcer-gutter tcer-gutter-num" />}
                <span className="tcer-gutter tcer-gutter-sign" />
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
          const intra = intraMap.get(idx);

          return (
            <div
              key={idx}
              className={rowClass}
              style={wrap ? { minWidth: 0, width: "100%" } : undefined}
            >
              {showOldCol && (
                <span className="tcer-gutter tcer-gutter-num tcer-num">
                  {oldNo}
                </span>
              )}
              {showNewCol && (
                <span className="tcer-gutter tcer-gutter-num tcer-num">
                  {newNo}
                </span>
              )}
              <span className="tcer-gutter tcer-gutter-sign">
                {k === "hunk" || k === "meta" ? "" : prefix}
              </span>
              <span
                className="diff-code"
                style={
                  wrap
                    ? {
                        whiteSpace: "pre-wrap",
                        overflowWrap: "anywhere",
                        wordBreak: "break-word",
                        minWidth: 0,
                      }
                    : undefined
                }
              >
                {intra ? (
                  <>
                    {intra.prefix}
                    <span
                      className={
                        k === "add" ? "diff-word-add" : "diff-word-del"
                      }
                    >
                      {intra.changed}
                    </span>
                    {intra.suffix}
                  </>
                ) : (
                  ln.text
                )}
              </span>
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
  defaultWrap = false,
}: {
  title?: string;
  code: string;
  maxHeight?: number;
  defaultWrap?: boolean;
}) {
  const lines = useMemo(
    () => (code || "").replace(/\r\n/g, "\n").split("\n"),
    [code],
  );
  const shouldFold = lines.length > 100;
  const [expanded, setExpanded] = useState(!shouldFold);
  const [wrap, setWrap] = useState(defaultWrap);
  const visible = expanded ? lines : lines.slice(0, 60);

  return (
    <div className="diff-box">
      <div className="diff-toolbar">
        <span className="tcer-num">{title || `${lines.length} 行`}</span>
        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          <button
            type="button"
            className={`btn btn-xs ${wrap ? "active" : ""}`.trim()}
            aria-pressed={wrap}
            title={wrap ? "关闭自动折行" : "开启自动折行"}
            onClick={() => setWrap((v) => !v)}
          >
            <WrapText size={12} />
            <span>自动折行</span>
          </button>
          {shouldFold && (
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => setExpanded((v) => !v)}
            >
              {expanded ? "收起预览" : `展开全部 ${lines.length} 行`}
            </button>
          )}
          <CopyButton text={code || ""} label="复制全文" className="btn btn-sm" />
        </div>
      </div>
      <div
        className={`diff-scroll ${wrap ? "diff-wrap" : ""}`.trim()}
        style={{ maxHeight, padding: "6px 0" }}
      >
        {visible.map((ln, idx) => (
          <div
            key={idx}
            className="diff-row"
            style={wrap ? { minWidth: 0, width: "100%" } : undefined}
          >
            <span className="tcer-gutter tcer-gutter-num tcer-num">
              {idx + 1}
            </span>
            <span
              className="diff-code"
              style={
                wrap
                  ? {
                      whiteSpace: "pre-wrap",
                      overflowWrap: "anywhere",
                      wordBreak: "break-word",
                      minWidth: 0,
                    }
                  : undefined
              }
            >
              {ln}
            </span>
          </div>
        ))}
        {!expanded && shouldFold && (
          <div
            className="diff-fold-banner"
            role="button"
            tabIndex={0}
            onClick={() => setExpanded(true)}
            onKeyDown={(e) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                setExpanded(true);
              }
            }}
          >
            已折叠剩余 {lines.length - visible.length} 行，点击展开全部输出
          </div>
        )}
      </div>
    </div>
  );
}

export interface CommandBlockProps {
  command: string;
  label?: string;
  copiedLabel?: string;
  toastMessage?: string;
  className?: string;
}

export function CommandBlock({
  command,
  label,
  copiedLabel = "已复制",
  toastMessage = "已复制终端命令",
  className = "",
}: CommandBlockProps) {
  return (
    <div className={`tcer-command-block ${className}`.trim()}>
      {label && (
        <span
          style={{
            fontSize: 11,
            color: "var(--fg-muted)",
            flexShrink: 0,
            userSelect: "none",
          }}
        >
          {label}
        </span>
      )}
      <Terminal
        size={13}
        style={{ color: "var(--fg-muted)", flexShrink: 0 }}
        aria-hidden="true"
      />
      <code
        className="tcer-mono"
        title={command}
        style={{
          flex: 1,
          minWidth: 0,
          overflowX: "auto",
          whiteSpace: "nowrap",
          fontSize: 12,
        }}
      >
        {command}
      </code>
      <CopyButton
        text={command}
        label="复制"
        copiedLabel={copiedLabel}
        toastMessage={toastMessage}
        className="btn btn-xs"
      />
    </div>
  );
}

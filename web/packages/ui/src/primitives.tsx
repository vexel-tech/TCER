import React, { useEffect, useState } from "react";
import { Check } from "lucide-react";
import {
  SourceIcon,
  formatProviderLabel,
  normalizeSourceId,
} from "./BrandIcons";
import type { MeteringBadgeDto, SourcePlane } from "./types";

export interface BadgeProps {
  tone?: "neutral" | "native" | "orch" | "success" | "warn" | "danger";
  title?: string;
  children: React.ReactNode;
}

export function Badge({ tone = "neutral", title, children }: BadgeProps) {
  return (
    <span className={`badge badge-${tone}`} title={title}>
      {children}
    </span>
  );
}

export function PlaneBadge({ plane }: { plane: SourcePlane }) {
  if (plane === "orchestration_flow") {
    return (
      <Badge tone="orch" title="编排流（调度多执行器并与本地会话核对）">
        编排流
      </Badge>
    );
  }
  return (
    <Badge tone="native" title="原生编程执行器">
      原生执行
    </Badge>
  );
}

export function MeteringBadge({
  badge,
  compact = false,
}: {
  badge: MeteringBadgeDto;
  compact?: boolean;
}) {
  if (compact && badge.kind === "exact") {
    return (
      <span
        className="status-dot status-dot-ok"
        title={`${badge.label}：${badge.detail}`}
      />
    );
  }
  const tone =
    badge.kind === "exact"
      ? "success"
      : badge.kind === "lower_bound"
        ? "warn"
        : "neutral";
  return (
    <Badge tone={tone} title={badge.detail}>
      {badge.label}
    </Badge>
  );
}

export function SourceBadge({
  source,
  iconKey,
  label,
  iconOnly = false,
}: {
  source: string;
  iconKey?: string;
  label?: string;
  iconOnly?: boolean;
}) {
  const { sourceKey, resolvedIconKey } = normalizeSourceId(source, iconKey);
  const text = label || formatProviderLabel(source, resolvedIconKey);
  if (iconOnly) {
    return (
      <span className="source-icon-chip" title={text}>
        <SourceIcon
          source={source}
          iconKey={resolvedIconKey}
          size={15}
          title={text}
        />
      </span>
    );
  }
  const isOrch = sourceKey === "t3";
  return (
    <Badge tone={isOrch ? "orch" : "native"} title={text}>
      <SourceIcon
        source={source}
        iconKey={resolvedIconKey}
        size={13}
        title={text}
      />
      <span>{text}</span>
    </Badge>
  );
}

export type ToastTone = "success" | "info" | "warn";

interface ToastMessageItem {
  id: number;
  message: string;
  tone: ToastTone;
}

let nextToastSeq = 1;
const toastListeners = new Set<(item: ToastMessageItem) => void>();

export function notifyToast(message: string, tone: ToastTone = "success"): void {
  const clean = (message || "").trim();
  if (!clean) return;
  const item: ToastMessageItem = {
    id: nextToastSeq++,
    message: clean,
    tone,
  };
  for (const fn of toastListeners) {
    fn(item);
  }
}

export function ToastHost() {
  const [items, setItems] = useState<ToastMessageItem[]>([]);

  useEffect(() => {
    const onToast = (item: ToastMessageItem) => {
      setItems((prev) => [...prev.slice(-2), item]);
      window.setTimeout(() => {
        setItems((prev) => prev.filter((x) => x.id !== item.id));
      }, 2200);
    };
    toastListeners.add(onToast);
    return () => {
      toastListeners.delete(onToast);
    };
  }, []);

  if (items.length === 0) return null;

  return (
    <div className="tcer-toast-host" aria-live="polite">
      {items.map((t) => {
        const dotColor =
          t.tone === "warn"
            ? "#f59e0b"
            : t.tone === "info"
              ? "#38bdf8"
              : "#22c55e";
        return (
          <div key={t.id} className="tcer-toast-pill">
            <span
              className="tcer-toast-dot"
              style={{ background: dotColor }}
            />
            <span>{t.message}</span>
          </div>
        );
      })}
    </div>
  );
}

export async function copyToClipboardToast(
  text: string,
  toastMessage = "已复制到剪贴板",
): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const ta = document.createElement("textarea");
    ta.value = text;
    document.body.appendChild(ta);
    ta.select();
    document.execCommand("copy");
    document.body.removeChild(ta);
  }
  notifyToast(toastMessage, "success");
}

export type ContextMenuEntry =
  | {
      kind?: "action";
      id: string;
      label: string;
      shortcut?: string;
      icon?: React.ReactNode;
      tone?: "default" | "accent" | "danger";
      disabled?: boolean;
      onSelect: () => void;
    }
  | {
      kind: "divider";
      id?: string;
    };

interface ActiveContextMenuState {
  seq: number;
  x: number;
  y: number;
  header?: string;
  items: ContextMenuEntry[];
}

let nextCtxSeq = 1;
const ctxMenuListeners = new Set<(st: ActiveContextMenuState | null) => void>();

export function openContextMenu(
  x: number,
  y: number,
  items: ContextMenuEntry[],
  header?: string,
): void {
  const filtered = items.filter(Boolean);
  if (filtered.length === 0) return;
  const st: ActiveContextMenuState = {
    seq: nextCtxSeq++,
    x,
    y,
    header,
    items: filtered,
  };
  for (const fn of ctxMenuListeners) {
    fn(st);
  }
}

export function closeContextMenu(): void {
  for (const fn of ctxMenuListeners) {
    fn(null);
  }
}

/* ==========================================================================
   Unified LIFO Overlay Keyboard Stack & Shared Role Labels
   ========================================================================== */

interface OverlayStackItem {
  id: number;
  getOnEscape: () => () => void;
}

let nextOverlayLayerId = 1;
const activeOverlayStack: OverlayStackItem[] = [];
let globalOverlayKeyListenerBound = false;

function ensureGlobalOverlayEscapeListener(): void {
  if (globalOverlayKeyListenerBound || typeof window === "undefined") return;
  globalOverlayKeyListenerBound = true;
  window.addEventListener(
    "keydown",
    (e: KeyboardEvent) => {
      if (e.key !== "Escape" || activeOverlayStack.length === 0) return;
      const top = activeOverlayStack[activeOverlayStack.length - 1];
      if (!top) return;
      e.preventDefault();
      e.stopPropagation();
      top.getOnEscape()();
    },
    true,
  );
}

export function hasActiveOverlay(): boolean {
  return activeOverlayStack.length > 0;
}

export function useOverlayLayer(active: boolean, onEscape: () => void): void {
  const cbRef = React.useRef(onEscape);
  cbRef.current = onEscape;

  useEffect(() => {
    if (!active) return;
    ensureGlobalOverlayEscapeListener();
    const id = nextOverlayLayerId++;
    activeOverlayStack.push({ id, getOnEscape: () => cbRef.current });
    return () => {
      const idx = activeOverlayStack.findIndex((item) => item.id === id);
      if (idx >= 0) {
        activeOverlayStack.splice(idx, 1);
      }
    };
  }, [active]);
}

const ROLE_ZH_LABELS: Record<string, string> = {
  eng: "程序",
  pm: "产品",
  prod: "制作人",
  design: "策划",
  designer: "设计",
  ux: "交互",
  qa: "测试",
  art: "美术",
  audio: "音频",
  data: "数据",
  ops: "运维",
  mgmt: "管理",
  other: "通用",
};

export function roleShortLabel(role?: unknown): string {
  const raw = role === null || role === undefined ? "" : String(role).trim();
  const k = raw.toLowerCase();
  if (!k) return "通用";
  return ROLE_ZH_LABELS[k] || raw || "通用";
}

export function ContextMenuHost() {
  const [menu, setMenu] = useState<ActiveContextMenuState | null>(null);
  const [activeIndex, setActiveIndex] = useState(0);
  const menuRef = React.useRef<HTMLDivElement | null>(null);
  const [clampedPos, setClampedPos] = useState<{ left: number; top: number }>({
    left: 0,
    top: 0,
  });

  useOverlayLayer(Boolean(menu), () => setMenu(null));

  useEffect(() => {
    const onMenu = (st: ActiveContextMenuState | null) => {
      setMenu(st);
      if (st) {
        const firstIdx = st.items.findIndex(
          (it) => it.kind !== "divider" && !it.disabled,
        );
        setActiveIndex(firstIdx >= 0 ? firstIdx : 0);
        setClampedPos({ left: st.x, top: st.y });
      }
    };
    ctxMenuListeners.add(onMenu);
    return () => {
      ctxMenuListeners.delete(onMenu);
    };
  }, []);

  useEffect(() => {
    if (!menu) return;
    const raf = window.requestAnimationFrame(() => {
      const el = menuRef.current;
      const w = el ? el.offsetWidth : 240;
      const h = el ? el.offsetHeight : 220;
      const vw = typeof window !== "undefined" ? window.innerWidth : 1280;
      const vh = typeof window !== "undefined" ? window.innerHeight : 800;
      const pad = 10;
      const left = Math.max(pad, Math.min(menu.x, vw - w - pad));
      const top = Math.max(pad, Math.min(menu.y, vh - h - pad));
      setClampedPos({ left, top });
    });

    const actionableIndices = menu.items
      .map((it, idx) =>
        it.kind !== "divider" && !it.disabled ? idx : -1,
      )
      .filter((idx) => idx >= 0);

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "ArrowDown" && actionableIndices.length > 0) {
        e.preventDefault();
        e.stopPropagation();
        const curPos = actionableIndices.indexOf(activeIndex);
        const nextPos =
          curPos < 0 ? 0 : (curPos + 1) % actionableIndices.length;
        setActiveIndex(actionableIndices[nextPos]);
      } else if (e.key === "ArrowUp" && actionableIndices.length > 0) {
        e.preventDefault();
        e.stopPropagation();
        const curPos = actionableIndices.indexOf(activeIndex);
        const nextPos =
          curPos <= 0
            ? actionableIndices.length - 1
            : curPos - 1;
        setActiveIndex(actionableIndices[nextPos]);
      } else if (e.key === "Enter") {
        const chosen = menu.items[activeIndex];
        if (chosen && chosen.kind !== "divider" && !chosen.disabled) {
          e.preventDefault();
          e.stopPropagation();
          setMenu(null);
          chosen.onSelect();
        }
      }
    };
    const onScrollOrBlur = () => setMenu(null);
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("blur", onScrollOrBlur);
    window.addEventListener("resize", onScrollOrBlur);
    window.addEventListener("scroll", onScrollOrBlur, true);
    return () => {
      window.cancelAnimationFrame(raf);
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("blur", onScrollOrBlur);
      window.removeEventListener("resize", onScrollOrBlur);
      window.removeEventListener("scroll", onScrollOrBlur, true);
    };
  }, [menu, activeIndex]);

  if (!menu) return null;

  return (
    <div
      className="tcer-ctx-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) {
          setMenu(null);
        }
      }}
      onContextMenu={(e) => {
        if (e.target === e.currentTarget) {
          e.preventDefault();
          setMenu(null);
        }
      }}
    >
      <div
        ref={menuRef}
        className="tcer-ctx-menu"
        role="menu"
        style={{
          left: clampedPos.left,
          top: clampedPos.top,
        }}
        onContextMenu={(e) => e.preventDefault()}
      >
        {menu.header && (
          <div className="tcer-ctx-header" title={menu.header}>
            {menu.header}
          </div>
        )}
        {menu.items.map((item, idx) => {
          if (item.kind === "divider") {
            return (
              <div
                key={item.id || `div-${idx}`}
                className="tcer-ctx-divider"
                role="separator"
              />
            );
          }
          const isFocused = idx === activeIndex;
          const toneClass =
            item.tone === "danger"
              ? "tcer-ctx-item-danger"
              : item.tone === "accent"
                ? "tcer-ctx-item-accent"
                : "";
          return (
            <button
              key={item.id}
              type="button"
              role="menuitem"
              disabled={item.disabled}
              className={`tcer-ctx-item ${toneClass} ${isFocused ? "active" : ""}`}
              onMouseEnter={() => {
                if (!item.disabled) setActiveIndex(idx);
              }}
              onClick={(e) => {
                e.stopPropagation();
                if (item.disabled) return;
                setMenu(null);
                item.onSelect();
              }}
            >
              <span className="tcer-ctx-item-main">
                {item.icon && (
                  <span className="tcer-ctx-item-icon">{item.icon}</span>
                )}
                <span className="tcer-ctx-item-label">{item.label}</span>
              </span>
              {item.shortcut && (
                <span className="tcer-ctx-item-kbd tcer-num">
                  {item.shortcut}
                </span>
              )}
            </button>
          );
        })}
      </div>
    </div>
  );
}

export function Keycap({ children }: { children: React.ReactNode }) {
  return <kbd className="tcer-kbd">{children}</kbd>;
}

/**
 * Replaces noisy OS user/temp home prefixes (`/Users/foo/`, `/home/foo/`, `C:\Users\foo\`, `/tmp/*_home/`)
 * with a crisp `~/` home shorthand for display while keeping full path available for tooltips.
 */
export function prettifyHomePath(raw: string | null | undefined): string {
  if (!raw) return "";
  const norm = raw.trim().replace(/\\/g, "/");
  return norm
    .replace(/^\/tmp\/tcer_[A-Za-z0-9_]+_home(?=\/|$)/, "~")
    .replace(/^\/(?:Users|home)\/[^/]+(?=\/|$)/, "~")
    .replace(/^[A-Za-z]:\/Users\/[^/]+(?=\/|$)/i, "~");
}

export function CopyButton({
  text,
  label = "复制",
  copiedLabel = "已复制",
  toastMessage,
  className = "btn btn-sm",
}: {
  text: string;
  label?: string;
  copiedLabel?: string;
  toastMessage?: string;
  className?: string;
}) {
  const [copied, setCopied] = useState(false);
  const handleCopy = async (e: React.MouseEvent) => {
    e.stopPropagation();
    const finish = () => {
      setCopied(true);
      notifyToast(
        toastMessage ||
          (label && label !== "复制" ? `已${label}` : "已复制到剪贴板"),
        "success",
      );
      setTimeout(() => setCopied(false), 1600);
    };
    try {
      await navigator.clipboard.writeText(text);
      finish();
    } catch {
      const ta = document.createElement("textarea");
      ta.value = text;
      document.body.appendChild(ta);
      ta.select();
      document.execCommand("copy");
      document.body.removeChild(ta);
      finish();
    }
  };
  return (
    <button
      type="button"
      className={className}
      style={
        copied
          ? {
              borderColor: "rgba(34, 197, 94, 0.45)",
              color: "#86efac",
            }
          : undefined
      }
      onClick={handleCopy}
    >
      {copied ? (
        <>
          <Check size={12} />
          <span>{copiedLabel}</span>
        </>
      ) : (
        label
      )}
    </button>
  );
}

interface ErrorBoundaryState {
  error: Error | null;
}

export interface ErrorBoundaryProps {
  fallbackTitle?: string;
  resetKey?: string;
  children: React.ReactNode;
}

export class ErrorBoundary extends React.Component<
  ErrorBoundaryProps,
  ErrorBoundaryState
> {
  constructor(props: ErrorBoundaryProps) {
    super(props);
    this.state = { error: null };
  }

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return { error };
  }

  componentDidUpdate(prevProps: ErrorBoundaryProps) {
    if (this.state.error && prevProps.resetKey !== this.props.resetKey) {
      this.setState({ error: null });
    }
  }

  render() {
    if (this.state.error) {
      return (
        <div
          className="card"
          style={{
            borderColor: "rgba(239, 68, 68, 0.35)",
            padding: "22px 20px",
          }}
        >
          <div style={{ fontWeight: 650, color: "#fca5a5", marginBottom: 6 }}>
            {this.props.fallbackTitle || "视图渲染遇到异常"}
          </div>
          <div
            className="tcer-mono"
            style={{
              fontSize: 12,
              color: "var(--fg-secondary)",
              marginBottom: 12,
            }}
          >
            {this.state.error.message}
          </div>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => this.setState({ error: null })}
          >
            重试渲染
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}

export function KpiCard({
  label,
  value,
  sub,
  compound = false,
  badge,
  tip,
}: {
  label: string;
  value: string;
  sub?: string;
  compound?: boolean;
  badge?: React.ReactNode;
  tip?: string;
}) {
  const isNa = value === "不适用";
  const isMoney = !isNa && !compound && value.trim().startsWith("$");
  return (
    <div className="kpi-card" title={tip}>
      <div className="kpi-label">
        <span>{label}</span>
        {badge}
      </div>
      <div
        className={`kpi-value ${
          isNa
            ? ""
            : compound
              ? "metric-val-compound"
              : isMoney
                ? "metric-val-cost"
                : "metric-val-basic"
        }`}
      >
        {isNa ? <span className="metric-val-na">不适用</span> : value}
      </div>
      {sub && <div className="kpi-sub">{sub}</div>}
    </div>
  );
}

export function SegmentedTabs<T extends string>({
  tabs,
  active,
  onChange,
}: {
  tabs: { id: T; label: string; badge?: string | number }[];
  active: T;
  onChange: (id: T) => void;
}) {
  return (
    <div className="seg-tabs" role="tablist">
      {tabs.map((t) => (
        <button
          key={t.id}
          type="button"
          role="tab"
          aria-selected={active === t.id}
          className={`seg-tab ${active === t.id ? "active" : ""}`}
          onClick={() => onChange(t.id)}
        >
          <span>{t.label}</span>
          {t.badge !== undefined && (
            <span
              className="tcer-num"
              style={{
                fontSize: 11,
                color: "var(--fg-muted)",
              }}
            >
              {t.badge}
            </span>
          )}
        </button>
      ))}
    </div>
  );
}

export function EmptyState({
  title,
  description,
  action,
}: {
  title: string;
  description?: string;
  action?: React.ReactNode;
}) {
  return (
    <div
      style={{
        padding: "72px 24px",
        textAlign: "center",
        color: "var(--fg-secondary)",
      }}
    >
      <div
        style={{
          fontSize: 18,
          fontWeight: 600,
          letterSpacing: "-0.02em",
          color: "var(--fg-white)",
          marginBottom: 8,
        }}
      >
        {title}
      </div>
      {description && (
        <div style={{ fontSize: 12.5, maxWidth: 420, margin: "0 auto 18px", color: "var(--fg-muted)" }}>
          {description}
        </div>
      )}
      {action && (
        <div style={{ display: "flex", justifyContent: "center" }}>
          {action}
        </div>
      )}
    </div>
  );
}

export function Modal({
  open,
  title,
  large = false,
  onClose,
  footer,
  children,
}: {
  open: boolean;
  title: React.ReactNode;
  large?: boolean;
  onClose: () => void;
  footer?: React.ReactNode;
  children: React.ReactNode;
}) {
  useOverlayLayer(open, onClose);

  if (!open) return null;
  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className={`modal-panel ${large ? "modal-panel-lg" : ""}`}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <div style={{ fontWeight: 650, fontSize: 14 }}>{title}</div>
          <button type="button" className="btn btn-sm btn-ghost" onClick={onClose}>
            关闭
          </button>
        </div>
        <div className="modal-body">{children}</div>
        {footer && <div className="modal-footer">{footer}</div>}
      </div>
    </div>
  );
}

export function Drawer({
  open,
  title,
  onClose,
  children,
}: {
  open: boolean;
  title: React.ReactNode;
  onClose: () => void;
  children: React.ReactNode;
}) {
  useOverlayLayer(open, onClose);

  if (!open) return null;
  return (
    <div className="drawer-backdrop" onClick={onClose}>
      <div className="drawer-panel" onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <div style={{ fontWeight: 650, fontSize: 14 }}>{title}</div>
          <button type="button" className="btn btn-sm btn-ghost" onClick={onClose}>
            收起
          </button>
        </div>
        <div className="modal-body">{children}</div>
      </div>
    </div>
  );
}

function MarkdownCodeFence({
  lang,
  codeLines,
}: {
  lang: string;
  codeLines: string[];
}) {
  const shouldFold = codeLines.length > 60;
  const [expanded, setExpanded] = useState(!shouldFold);
  const rawCode = codeLines.join("\n");
  const visibleLines = expanded ? codeLines : codeLines.slice(0, 45);

  return (
    <div className="diff-box" style={{ margin: "10px 0" }}>
      <div className="diff-toolbar">
        <span className="tcer-num">
          {lang ? `${lang} (${codeLines.length} 行)` : `代码片段 (${codeLines.length} 行)`}
        </span>
        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          {shouldFold && (
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => setExpanded((v) => !v)}
            >
              {expanded ? "收起预览" : `展开全部 ${codeLines.length} 行`}
            </button>
          )}
          <CopyButton text={rawCode} label="复制代码" className="btn btn-sm" />
        </div>
      </div>
      <div className="diff-scroll" style={{ padding: "8px 0" }}>
        {visibleLines.map((cl, ci) => (
          <div key={ci} className="diff-row">
            <span className="tcer-gutter">{ci + 1}</span>
            <span className="diff-code">{cl}</span>
          </div>
        ))}
        {!expanded && shouldFold && (
          <div
            className="diff-fold-banner"
            onClick={() => setExpanded(true)}
            role="button"
            tabIndex={0}
            onKeyDown={(e) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                setExpanded(true);
              }
            }}
          >
            已折叠剩余 {codeLines.length - visibleLines.length} 行，点击展开完整代码
          </div>
        )}
      </div>
    </div>
  );
}

function splitMarkdownTableRow(line: string): string[] {
  const trimmed = line.trim();
  const inner = trimmed
    .replace(/^\|/, "")
    .replace(/\|$/, "");
  return inner.split("|").map((cell) => cell.trim());
}

function isMarkdownTableSeparator(line: string): boolean {
  const trimmed = line.trim();
  if (!trimmed.includes("|") && !trimmed.includes("-")) return false;
  const cells = splitMarkdownTableRow(trimmed);
  return (
    cells.length >= 2 &&
    cells.every((c) => /^:?-{2,}:?$/.test(c))
  );
}

/**
 * Pure-React zero-XSS Markdown renderer supporting headings, fenced code blocks
 * (with non-selectable line numbers, copy button & >60-line folding), GFM tables,
 * bullet & numbered lists, horizontal rules, blockquotes, bold/italic text, and inline code.
 */
export function MarkdownBlock({ text }: { text: string }) {
  if (!text) return null;
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  const elements: React.ReactNode[] = [];
  let i = 0;

  const renderInline = (line: string): React.ReactNode[] => {
    const parts = line.split(
      /(`[^`]+`|\*\*[^*]+\*\*|\[[^\]]+\]\(https?:\/\/[^\s)]+\))/g,
    );
    return parts.map((part, idx) => {
      if (part.startsWith("`") && part.endsWith("`") && part.length >= 2) {
        return <code key={idx}>{part.slice(1, -1)}</code>;
      }
      if (part.startsWith("**") && part.endsWith("**") && part.length >= 4) {
        return <strong key={idx}>{part.slice(2, -2)}</strong>;
      }
      const linkMatch = /^\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)$/.exec(part);
      if (linkMatch) {
        return (
          <a
            key={idx}
            href={linkMatch[2]}
            target="_blank"
            rel="noopener noreferrer"
            style={{ color: "var(--accent-native-bright)", textDecoration: "underline" }}
          >
            {linkMatch[1]}
          </a>
        );
      }
      return <React.Fragment key={idx}>{part}</React.Fragment>;
    });
  };

  while (i < lines.length) {
    const ln = lines[i];

    // 1. Fenced Code Block
    if (ln.trimStart().startsWith("```")) {
      const lang = ln.trim().slice(3).trim();
      const codeLines: string[] = [];
      i++;
      while (i < lines.length && !lines[i].trimStart().startsWith("```")) {
        codeLines.push(lines[i]);
        i++;
      }
      i++; // skip closing fence
      elements.push(
        <MarkdownCodeFence
          key={`code-${i}`}
          lang={lang}
          codeLines={codeLines}
        />,
      );
      continue;
    }

    // 2. Horizontal Rule
    if (/^\s*(?:---|\*\*\*|___)\s*$/.test(ln)) {
      elements.push(
        <hr
          key={`hr-${i}`}
          style={{
            border: "none",
            borderTop: "1px solid var(--border-subtle)",
            margin: "12px 0",
          }}
        />,
      );
      i++;
      continue;
    }

    // 3. GFM Markdown Table
    if (
      ln.includes("|") &&
      i + 1 < lines.length &&
      isMarkdownTableSeparator(lines[i + 1])
    ) {
      const headers = splitMarkdownTableRow(ln);
      const sepCells = splitMarkdownTableRow(lines[i + 1]);
      const aligns = sepCells.map((c) => {
        if (c.startsWith(":") && c.endsWith(":")) return "center" as const;
        if (c.endsWith(":")) return "right" as const;
        return "left" as const;
      });
      i += 2;
      const bodyRows: string[][] = [];
      while (
        i < lines.length &&
        lines[i].trim().includes("|") &&
        lines[i].trim() !== ""
      ) {
        bodyRows.push(splitMarkdownTableRow(lines[i]));
        i++;
      }
      elements.push(
        <div
          key={`tbl-${i}`}
          className="data-table-wrap"
          style={{ margin: "10px 0" }}
        >
          <table className="data-table" style={{ fontSize: 12 }}>
            <thead>
              <tr>
                {headers.map((h, hi) => (
                  <th
                    key={hi}
                    className={aligns[hi] === "right" ? "num" : undefined}
                    style={
                      aligns[hi] === "center" ? { textAlign: "center" } : undefined
                    }
                  >
                    {renderInline(h)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {bodyRows.map((row, ri) => (
                <tr key={ri}>
                  {headers.map((_, ci) => {
                    const cell = row[ci] ?? "";
                    const isRight =
                      aligns[ci] === "right" ||
                      /^[$+-]?[\d,.]+[%KMBkmb]?$/.test(cell.trim());
                    return (
                      <td
                        key={ci}
                        className={isRight ? "num" : undefined}
                        style={
                          aligns[ci] === "center"
                            ? { textAlign: "center" }
                            : undefined
                        }
                      >
                        {renderInline(cell)}
                      </td>
                    );
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        </div>,
      );
      continue;
    }

    // 4. Headings
    const hMatch = /^(#{1,4})\s+(.*)$/.exec(ln);
    if (hMatch) {
      const level = hMatch[1].length;
      const content = renderInline(hMatch[2]);
      if (level === 1) elements.push(<h1 key={i}>{content}</h1>);
      else if (level === 2) elements.push(<h2 key={i}>{content}</h2>);
      else if (level === 3) elements.push(<h3 key={i}>{content}</h3>);
      else elements.push(<h4 key={i}>{content}</h4>);
      i++;
      continue;
    }

    // 5. Blockquotes (group consecutive `>` lines)
    if (ln.trimStart().startsWith(">")) {
      const quoteLines: React.ReactNode[] = [];
      while (i < lines.length && lines[i].trimStart().startsWith(">")) {
        const qText = lines[i].trimStart().replace(/^>\s?/, "");
        quoteLines.push(
          <div key={i}>{renderInline(qText)}</div>,
        );
        i++;
      }
      elements.push(<blockquote key={`bq-${i}`}>{quoteLines}</blockquote>);
      continue;
    }

    // 6. Unordered Lists
    if (/^\s*[-*+]\s+/.test(ln)) {
      const items: React.ReactNode[] = [];
      while (i < lines.length && /^\s*[-*+]\s+/.test(lines[i])) {
        const cleaned = lines[i].replace(/^\s*[-*+]\s+/, "");
        items.push(<li key={i}>{renderInline(cleaned)}</li>);
        i++;
      }
      elements.push(<ul key={`ul-${i}`}>{items}</ul>);
      continue;
    }

    // 7. Ordered Lists (`1. `, `2. `)
    if (/^\s*\d+\.\s+/.test(ln)) {
      const items: React.ReactNode[] = [];
      while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i])) {
        const cleaned = lines[i].replace(/^\s*\d+\.\s+/, "");
        items.push(<li key={i}>{renderInline(cleaned)}</li>);
        i++;
      }
      elements.push(<ol key={`ol-${i}`}>{items}</ol>);
      continue;
    }

    if (ln.trim() === "") {
      i++;
      continue;
    }

    elements.push(<p key={i}>{renderInline(ln)}</p>);
    i++;
  }

  return <div className="md-prose">{elements}</div>;
}

/**
 * Global T3-style dark client TooltipHost.
 * Intercepts native HTML `title` attributes on hover so WebView2 never flashes
 * legacy white browser tooltips, rendering a crisp dark floating popover aligned
 * with native desktop client aesthetics.
 */
export function TooltipHost() {
  const [tip, setTip] = useState<{
    text: string;
    anchorRect: DOMRect;
    placement: "top" | "bottom";
    left: number;
    top: number;
  } | null>(null);
  const tipRef = React.useRef<HTMLDivElement | null>(null);
  const activeElRef = React.useRef<Element | null>(null);
  const openTimerRef = React.useRef<number | null>(null);
  const lastClosedAtRef = React.useRef<number>(0);

  useEffect(() => {
    const clearTimer = () => {
      if (openTimerRef.current !== null) {
        window.clearTimeout(openTimerRef.current);
        openTimerRef.current = null;
      }
    };

    const hide = () => {
      clearTimer();
      if (activeElRef.current) {
        activeElRef.current = null;
        lastClosedAtRef.current = Date.now();
      }
      setTip(null);
    };

    const findTipTarget = (start: EventTarget | null): Element | null => {
      if (!(start instanceof Element)) return null;
      return start.closest("[title], [data-tcer-tip]");
    };

    const extractTipText = (el: Element): string => {
      if (el.hasAttribute("title")) {
        const raw = (el.getAttribute("title") || "").trim();
        el.removeAttribute("title");
        if (raw) {
          el.setAttribute("data-tcer-tip", raw);
        } else {
          el.removeAttribute("data-tcer-tip");
        }
        return raw;
      }
      return (el.getAttribute("data-tcer-tip") || "").trim();
    };

    const showForElement = (el: Element, text: string) => {
      const rect = el.getBoundingClientRect();
      if (rect.width === 0 && rect.height === 0) return;
      const vw = window.innerWidth;
      const placement: "top" | "bottom" = rect.top > 72 ? "top" : "bottom";
      const centerX = rect.left + rect.width / 2;
      const left = Math.max(12, Math.min(centerX, vw - 12));
      const top = placement === "top" ? rect.top - 8 : rect.bottom + 8;
      setTip({ text, anchorRect: rect, placement, left, top });
    };

    const onMouseOver = (e: MouseEvent) => {
      const target = findTipTarget(e.target);
      if (!target) {
        if (activeElRef.current) hide();
        return;
      }
      if (target === activeElRef.current) return;
      const text = extractTipText(target);
      if (!text) {
        hide();
        return;
      }
      clearTimer();
      activeElRef.current = target;
      const warm = Date.now() - lastClosedAtRef.current < 360;
      const delay = warm ? 70 : 260;
      openTimerRef.current = window.setTimeout(() => {
        openTimerRef.current = null;
        if (activeElRef.current === target && document.contains(target)) {
          showForElement(target, text);
        }
      }, delay);
    };

    const onMouseOut = (e: MouseEvent) => {
      const cur = activeElRef.current;
      if (!cur) return;
      const next = e.relatedTarget instanceof Element ? e.relatedTarget : null;
      if (next && cur.contains(next)) return;
      hide();
    };

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") hide();
    };

    document.addEventListener("mouseover", onMouseOver, true);
    document.addEventListener("mouseout", onMouseOut, true);
    document.addEventListener("pointerdown", hide, true);
    window.addEventListener("scroll", hide, true);
    window.addEventListener("blur", hide);
    window.addEventListener("resize", hide);
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      clearTimer();
      document.removeEventListener("mouseover", onMouseOver, true);
      document.removeEventListener("mouseout", onMouseOut, true);
      document.removeEventListener("pointerdown", hide, true);
      window.removeEventListener("scroll", hide, true);
      window.removeEventListener("blur", hide);
      window.removeEventListener("resize", hide);
      window.removeEventListener("keydown", onKeyDown, true);
    };
  }, []);

  useEffect(() => {
    if (!tip || !tipRef.current) return;
    const el = tipRef.current;
    const w = el.offsetWidth;
    const h = el.offsetHeight;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const pad = 10;
    const rect = tip.anchorRect;

    let placement = tip.placement;
    let top =
      placement === "top" ? rect.top - h - 8 : rect.bottom + 8;
    if (placement === "top" && top < pad) {
      placement = "bottom";
      top = rect.bottom + 8;
    } else if (placement === "bottom" && top + h > vh - pad) {
      placement = "top";
      top = Math.max(pad, rect.top - h - 8);
    }

    const idealLeft = rect.left + rect.width / 2 - w / 2;
    const left = Math.max(pad, Math.min(idealLeft, vw - w - pad));
    el.style.left = `${Math.round(left)}px`;
    el.style.top = `${Math.round(top)}px`;
    el.style.opacity = "1";
    el.style.transform = "translateY(0)";
  }, [tip]);

  if (!tip) return null;

  const lines = tip.text.split("\n").filter((l) => l.length > 0);

  return (
    <div
      ref={tipRef}
      role="tooltip"
      className="tcer-tooltip"
      style={{
        left: Math.round(tip.left),
        top: Math.round(tip.top),
        opacity: 0,
        transform:
          tip.placement === "top" ? "translateY(3px)" : "translateY(-3px)",
      }}
    >
      {lines.length <= 1 ? (
        <span>{tip.text}</span>
      ) : (
        <div className="tcer-tooltip-lines">
          <div className="tcer-tooltip-head">{lines[0]}</div>
          {lines.slice(1).map((line, i) => (
            <div key={i} className="tcer-tooltip-sub">
              {line}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

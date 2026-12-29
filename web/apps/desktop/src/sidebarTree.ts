import React from "react";
import type { AnalyzedProjectDto } from "@tcer/ui";

/* ==========================================================================
   Offline Canvas Font Availability Probe (matching T3 Code appearanceFonts.ts)
   Zero network requests; hides uninstalled families like Inter Variable.
   ========================================================================== */

export interface FontOption {
  readonly id: string;
  readonly label: string;
  readonly css: string;
  readonly bundled?: boolean;
  readonly probeFamily?: string;
}

export const UI_FONT_OPTIONS: readonly FontOption[] = [
  {
    id: "google-sans",
    label: "Google Sans",
    css: '"Google Sans", "Microsoft YaHei UI", sans-serif',
    bundled: true,
  },
  {
    id: "inter",
    label: "Inter Variable",
    css: '"Inter Variable", "Inter", "Segoe UI", "Microsoft YaHei UI", sans-serif',
    probeFamily: '"Inter Variable", "Inter"',
  },
  {
    id: "segoe-ui",
    label: "Segoe UI",
    css: '"Segoe UI", "Microsoft YaHei UI", sans-serif',
    probeFamily: '"Segoe UI"',
  },
  {
    id: "yahei",
    label: "微软雅黑",
    css: '"Microsoft YaHei UI", "PingFang SC", sans-serif',
    probeFamily: '"Microsoft YaHei UI", "PingFang SC"',
  },
  {
    id: "system",
    label: "系统默认",
    css: 'system-ui, -apple-system, "Segoe UI", sans-serif',
    bundled: true,
  },
] as const;

export const MONO_FONT_OPTIONS: readonly FontOption[] = [
  {
    id: "google-sans-code",
    label: "Google Sans Code",
    css: '"Google Sans Code", "Consolas", monospace',
    bundled: true,
  },
  {
    id: "consolas",
    label: "Consolas",
    css: '"Consolas", "Google Sans Code", monospace',
    probeFamily: '"Consolas"',
  },
  {
    id: "cascadia",
    label: "Cascadia Code",
    css: '"Cascadia Code", "Cascadia Mono", "Consolas", monospace',
    probeFamily: '"Cascadia Code", "Cascadia Mono"',
  },
  {
    id: "jetbrains",
    label: "JetBrains Mono",
    css: '"JetBrains Mono", "Consolas", monospace',
    probeFamily: '"JetBrains Mono"',
  },
  {
    id: "system-mono",
    label: "系统等宽",
    css: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
    bundled: true,
  },
] as const;

export const UI_FONT_SIZES = [11, 12, 13, 14, 15, 16, 17, 18] as const;
export const MONO_FONT_SIZES = [10, 11, 12, 13, 14, 15, 16, 17, 18] as const;

export const DEFAULT_UI_FONT_ID = "google-sans";
export const DEFAULT_UI_FONT_SIZE = 14;
export const DEFAULT_MONO_FONT_ID = "google-sans-code";
export const DEFAULT_MONO_FONT_SIZE = 13;
export const DEFAULT_SIDEBAR_WIDTH = 276;
export const MIN_SIDEBAR_WIDTH = 264;
export const MAX_SIDEBAR_WIDTH = 420;
export const DEFAULT_CONTRAST_PCT = 100;
export const DEFAULT_GLASS_OPACITY_PCT = 82;
export type ChatWidthMode = "comfortable" | "wide" | "full";
export const DEFAULT_CHAT_WIDTH: ChatWidthMode = "comfortable";
export const DEFAULT_SHOW_SIDEBAR_BACKDROP = true;
export const MAX_WORKSPACE_CACHE = 12;
export const PREVIEW_SESSION_LIMIT = 8;

const FONT_PROBE_TEXT = "mmmmmmmmMMWli1O0@# fjord";
const PROBE_FONT_SIZE = 16;
let fontProbeContext: CanvasRenderingContext2D | null | undefined;
const fontProbeCache = new Map<string, boolean>();

function quoteFontFamilyName(name: string): string {
  const bare = name.trim();
  if (bare.length === 0) return "";
  if (/^(['"]).*\1$/.test(bare)) return bare;
  if (/^[a-zA-Z][a-zA-Z0-9-]*$/.test(bare)) return bare;
  return `"${bare.replaceAll('"', "")}"`;
}

function cssFontFamilies(input: string): string | null {
  const families = input
    .split(",")
    .map(quoteFontFamilyName)
    .filter((name) => name.length > 0);
  return families.length > 0 ? families.join(", ") : null;
}

function probeWidth(fontList: string): number | null {
  if (typeof document === "undefined") return null;
  if (fontProbeContext === undefined) {
    fontProbeContext = document.createElement("canvas").getContext("2d");
  }
  if (fontProbeContext === null) return null;
  fontProbeContext.font = `${PROBE_FONT_SIZE}px ${fontList}`;
  return fontProbeContext.measureText(FONT_PROBE_TEXT).width;
}

/** Pure offline canvas probe matching T3 Code's appearanceFonts.ts. */
export function isFontFamilyAvailable(family: string): boolean {
  const cached = fontProbeCache.get(family);
  if (cached !== undefined) return cached;
  const families = cssFontFamilies(family);
  if (families === null) return false;
  if (/^(system-ui|sans-serif|serif|monospace|ui-monospace)$/i.test(families)) {
    fontProbeCache.set(family, true);
    return true;
  }
  try {
    for (const generic of ["monospace", "serif", "sans-serif"]) {
      const baseline = probeWidth(generic);
      const candidate = probeWidth(`${families}, ${generic}`);
      if (baseline === null || candidate === null) {
        fontProbeCache.set(family, false);
        return false;
      }
      if (candidate !== baseline) {
        fontProbeCache.set(family, true);
        return true;
      }
    }
    fontProbeCache.set(family, false);
    return false;
  } catch {
    fontProbeCache.set(family, false);
    return false;
  }
}

export function filterAvailableFonts(
  options: readonly FontOption[],
): FontOption[] {
  return options.filter(
    (opt) =>
      opt.bundled ||
      !opt.probeFamily ||
      isFontFamilyAvailable(opt.probeFamily),
  );
}

/* ==========================================================================
   Dynamic Contrast, Glass Opacity & Chat Width CSS Variables
   ========================================================================== */

export function applyAppearanceContrast(contrastPct: number): void {
  if (typeof document === "undefined") return;
  const clamped = Math.max(75, Math.min(150, Math.round(contrastPct)));
  const root = document.documentElement.style;
  if (clamped <= 100) {
    root.setProperty("--appearance-contrast-base", `${clamped}%`);
    root.setProperty("--appearance-contrast-boost", "0%");
    root.setProperty("--appearance-contrast-border-boost", "0%");
  } else {
    const extra = clamped - 100;
    root.setProperty("--appearance-contrast-base", "100%");
    root.setProperty(
      "--appearance-contrast-boost",
      `${Math.round(extra * 0.7)}%`,
    );
    root.setProperty(
      "--appearance-contrast-border-boost",
      `${Math.round(extra * 0.4)}%`,
    );
  }
}

export function applyGlassOpacity(opacityPct: number): void {
  if (typeof document === "undefined") return;
  const clamped = Math.max(60, Math.min(100, Math.round(opacityPct)));
  const root = document.documentElement.style;
  root.setProperty("--glass-opacity", `${clamped}%`);
  if (clamped >= 100) {
    root.setProperty("--glass-blur", "0px");
    root.setProperty("--glass-saturation", "1");
  } else {
    root.setProperty("--glass-blur", "16px");
    root.setProperty("--glass-saturation", "1.08");
  }
}

export function applyChatWidth(width: ChatWidthMode): void {
  if (typeof document === "undefined") return;
  document.documentElement.setAttribute("data-chat-width", width);
}

/* ==========================================================================
   12-Entry Frontend LRU Cache for Analyzed Workspaces
   ========================================================================== */

export function upsertLruWorkspaceCache(
  prev: Record<string, AnalyzedProjectDto>,
  key: string,
  value: AnalyzedProjectDto,
  maxEntries = MAX_WORKSPACE_CACHE,
): Record<string, AnalyzedProjectDto> {
  const next: Record<string, AnalyzedProjectDto> = {};
  const keys = Object.keys(prev).filter((k) => k !== key);
  const start = Math.max(0, keys.length - (maxEntries - 1));
  for (let i = start; i < keys.length; i++) {
    const k = keys[i];
    next[k] = prev[k];
  }
  next[key] = value;
  return next;
}

export function touchLruWorkspaceCache(
  prev: Record<string, AnalyzedProjectDto>,
  key: string,
): Record<string, AnalyzedProjectDto> {
  if (!(key in prev)) return prev;
  const keys = Object.keys(prev);
  if (keys[keys.length - 1] === key) return prev;
  const next: Record<string, AnalyzedProjectDto> = {};
  for (const k of keys) {
    if (k !== key) next[k] = prev[k];
  }
  next[key] = prev[key];
  return next;
}

/* ==========================================================================
   Keyboard & IME Guard Helpers + Sidebar Tree Navigation
   ========================================================================== */

export function isComposingOrHandled(
  e: KeyboardEvent | React.KeyboardEvent,
): boolean {
  const native = "nativeEvent" in e ? e.nativeEvent : e;
  return Boolean(
    e.defaultPrevented ||
      native.isComposing ||
      (native as KeyboardEvent).keyCode === 229,
  );
}

export function isEditableElement(el: EventTarget | null): boolean {
  if (!(el instanceof HTMLElement)) return false;
  const tag = el.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  if (el.isContentEditable) return true;
  return Boolean(el.closest("[contenteditable='true']"));
}

export function handleSidebarTreeKeyDown(
  e: React.KeyboardEvent<HTMLElement>,
  container: HTMLElement | null,
  opts: {
    isExpanded: (wsId: string) => boolean;
    setExpanded: (wsId: string, expanded: boolean) => void;
  },
): void {
  if (isComposingOrHandled(e) || !container) return;
  const target = e.target as HTMLElement | null;
  if (!target) return;
  if (target.tagName === "INPUT" || target.tagName === "TEXTAREA") return;

  const currentItem = target.closest<HTMLElement>("[data-tree-item]");
  if (!currentItem || !container.contains(currentItem)) return;

  const items = Array.from(
    container.querySelectorAll<HTMLElement>("[data-tree-item]"),
  );
  if (items.length === 0) return;

  const idx = items.indexOf(currentItem);
  if (idx < 0) return;

  const kind = currentItem.dataset.treeItem;
  const wsId = currentItem.dataset.wsId || "";

  if (e.key === "ArrowDown") {
    e.preventDefault();
    const next = items[Math.min(items.length - 1, idx + 1)];
    next?.focus();
    next?.scrollIntoView({ block: "nearest" });
    return;
  }

  if (e.key === "ArrowUp") {
    e.preventDefault();
    const prev = items[Math.max(0, idx - 1)];
    prev?.focus();
    prev?.scrollIntoView({ block: "nearest" });
    return;
  }

  if (e.key === "Home") {
    e.preventDefault();
    items[0]?.focus();
    items[0]?.scrollIntoView({ block: "nearest" });
    return;
  }

  if (e.key === "End") {
    e.preventDefault();
    const last = items[items.length - 1];
    last?.focus();
    last?.scrollIntoView({ block: "nearest" });
    return;
  }

  if (e.key === "ArrowRight") {
    if (kind === "project" && wsId) {
      e.preventDefault();
      if (!opts.isExpanded(wsId)) {
        opts.setExpanded(wsId, true);
      } else {
        const firstChild = items.find(
          (el) => el.dataset.treeItem === "session" && el.dataset.wsId === wsId,
        );
        firstChild?.focus();
        firstChild?.scrollIntoView({ block: "nearest" });
      }
    }
    return;
  }

  if (e.key === "ArrowLeft") {
    if (kind === "session" && wsId) {
      e.preventDefault();
      const parentProj = items.find(
        (el) => el.dataset.treeItem === "project" && el.dataset.wsId === wsId,
      );
      parentProj?.focus();
      parentProj?.scrollIntoView({ block: "nearest" });
      return;
    }
    if (kind === "project" && wsId && opts.isExpanded(wsId)) {
      e.preventDefault();
      opts.setExpanded(wsId, false);
    }
    return;
  }

  if ((e.shiftKey && e.key === "F10") || e.key === "ContextMenu") {
    e.preventDefault();
    const rect = currentItem.getBoundingClientRect();
    currentItem.dispatchEvent(
      new MouseEvent("contextmenu", {
        bubbles: true,
        cancelable: true,
        clientX: Math.round(rect.left + Math.min(rect.width * 0.5, 140)),
        clientY: Math.round(rect.top + rect.height * 0.5),
      }),
    );
  }
}

/* ==========================================================================
   Inline Release Notes **Bold** Renderer (no raw ** markers)
   ========================================================================== */

export function renderInlineBold(text: string): React.ReactNode {
  const parts = text.split(/(\*\*[^*]+\*\*|`[^`]+`)/g);
  if (parts.length === 1) return text;
  return parts.map((part, i) => {
    if (part.startsWith("**") && part.endsWith("**") && part.length > 4) {
      return React.createElement(
        "strong",
        {
          key: i,
          style: { color: "var(--fg-white)", fontWeight: 600 },
        },
        part.slice(2, -2),
      );
    }
    if (part.startsWith("`") && part.endsWith("`") && part.length > 2) {
      return React.createElement(
        "code",
        {
          key: i,
          className: "tcer-mono",
          style: {
            fontSize: "0.9em",
            padding: "0 4px",
            borderRadius: 4,
            background: "rgba(255, 255, 255, 0.07)",
            color: "var(--fg-primary)",
          },
        },
        part.slice(1, -1),
      );
    }
    return part;
  });
}

/* ==========================================================================
   Crisp Standard Overlapping-Window Restore SVG (replaces Lucide <Copy />)
   ========================================================================== */

export function WindowRestoreIcon({ size = 12 }: { size?: number }) {
  return React.createElement(
    "svg",
    {
      width: size,
      height: size,
      viewBox: "0 0 12 12",
      fill: "none",
      stroke: "currentColor",
      strokeWidth: 1.2,
      strokeLinecap: "square",
      strokeLinejoin: "miter",
      "aria-hidden": true,
    },
    React.createElement("path", {
      d: "M3.5 3.5V1.5H10.5V8.5H8.5",
    }),
    React.createElement("rect", {
      x: 1.5,
      y: 3.5,
      width: 7,
      height: 7,
    }),
  );
}

/* ==========================================================================
   Self-Contained Spinning Arc Icon for Update Checking / Applying State
   ========================================================================== */

export function UpdateSpinnerIcon({ size = 14.5 }: { size?: number }) {
  return React.createElement(
    "svg",
    {
      width: size,
      height: size,
      viewBox: "0 0 24 24",
      fill: "none",
      stroke: "currentColor",
      strokeWidth: 2,
      strokeLinecap: "round",
      "aria-hidden": true,
    },
    React.createElement("circle", {
      cx: 12,
      cy: 12,
      r: 9,
      strokeOpacity: 0.2,
    }),
    React.createElement(
      "path",
      { d: "M21 12a9 9 0 0 0-9-9" },
      React.createElement("animateTransform", {
        attributeName: "transform",
        type: "rotate",
        from: "0 12 12",
        to: "360 12 12",
        dur: "0.85s",
        repeatCount: "indefinite",
      }),
    ),
  );
}

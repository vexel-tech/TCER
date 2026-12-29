import React, { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown, X } from "lucide-react";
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

export type ToastTone = "success" | "info" | "warn" | "danger";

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
    const timers = new Set<number>();
    const onToast = (item: ToastMessageItem) => {
      setItems((prev) => [...prev.slice(-2), item]);
      const duration = item.tone === "danger" ? 3600 : 2200;
      const timerId = window.setTimeout(() => {
        timers.delete(timerId);
        setItems((prev) => prev.filter((x) => x.id !== item.id));
      }, duration);
      timers.add(timerId);
    };
    toastListeners.add(onToast);
    return () => {
      toastListeners.delete(onToast);
      for (const timerId of timers) {
        window.clearTimeout(timerId);
      }
      timers.clear();
    };
  }, []);

  if (items.length === 0) return null;

  return (
    <div className="tcer-toast-host" role="status" aria-live="polite" aria-atomic="false">
      {items.map((t) => {
        const dotColor =
          t.tone === "danger"
            ? "#ef4444"
            : t.tone === "warn"
              ? "#f59e0b"
              : t.tone === "info"
                ? "#38bdf8"
                : "#22c55e";
        return (
          <div key={t.id} className="tcer-toast-pill" data-tone={t.tone}>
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

export type ContextMenuItem = ContextMenuEntry;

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
  for (const dismiss of Array.from(floatingLayerDismissers)) {
    try {
      dismiss();
    } catch {
      // ignore dismiss errors
    }
  }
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
   Unified LIFO Overlay Keyboard Stack, Floating Layer Coordination & Focus Trap
   ========================================================================== */

interface OverlayStackItem {
  id: number;
  getOnEscape: () => () => void;
}

let nextOverlayLayerId = 1;
const activeOverlayStack: OverlayStackItem[] = [];
let globalOverlayKeyListenerBound = false;

const floatingLayerDismissers = new Set<() => void>();

export function registerFloatingLayer(dismiss: () => void): () => void {
  floatingLayerDismissers.add(dismiss);
  return () => {
    floatingLayerDismissers.delete(dismiss);
  };
}

export function dismissAllFloatingLayers(): void {
  closeContextMenu();
  for (const dismiss of Array.from(floatingLayerDismissers)) {
    try {
      dismiss();
    } catch {
      // ignore dismiss errors
    }
  }
}

function ensureGlobalOverlayEscapeListener(): void {
  if (globalOverlayKeyListenerBound || typeof window === "undefined") return;
  globalOverlayKeyListenerBound = true;
  window.addEventListener(
    "keydown",
    (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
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
  const cbRef = useRef(onEscape);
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

const FOCUSABLE_SELECTOR = [
  "a[href]",
  "button:not([disabled])",
  "input:not([disabled]):not([type='hidden'])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  "[tabindex]:not([tabindex='-1'])",
  "[contenteditable='true']",
].join(", ");

function getFocusableElements(container: HTMLElement): HTMLElement[] {
  const nodes = container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR);
  const out: HTMLElement[] = [];
  for (let i = 0; i < nodes.length; i++) {
    const el = nodes[i];
    if (el.tabIndex < 0) continue;
    if (el.getAttribute("aria-hidden") === "true") continue;
    if (el.closest("[aria-hidden='true'], [inert]")) continue;
    const style = window.getComputedStyle(el);
    if (style.display === "none" || style.visibility === "hidden") continue;
    if (el.offsetParent === null && style.position !== "fixed") continue;
    out.push(el);
  }
  return out;
}

let nextFocusTrapId = 1;
const activeFocusTrapStack: number[] = [];

export function useFocusTrap(
  open: boolean,
  panelRef: React.RefObject<HTMLElement | null>,
  initialFocusRef?: React.RefObject<HTMLElement | null>,
): void {
  useEffect(() => {
    if (!open || typeof document === "undefined") return;

    const trapId = nextFocusTrapId++;
    activeFocusTrapStack.push(trapId);

    const previousActive =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    let focusWasInside = true;

    const panel = panelRef.current;
    if (panel) {
      if (!panel.contains(document.activeElement)) {
        const explicit = initialFocusRef?.current;
        if (explicit && panel.contains(explicit)) {
          explicit.focus({ preventScroll: true });
        } else {
          const focusables = getFocusableElements(panel);
          if (focusables.length > 0) {
            focusables[0].focus({ preventScroll: true });
          } else {
            panel.focus({ preventScroll: true });
          }
        }
      }
    }

    const onFocusIn = (e: FocusEvent) => {
      if (activeFocusTrapStack[activeFocusTrapStack.length - 1] !== trapId) {
        return;
      }
      const curPanel = panelRef.current;
      if (!curPanel) return;
      if (e.target instanceof Node && curPanel.contains(e.target)) {
        focusWasInside = true;
      } else if (
        e.target instanceof HTMLElement &&
        e.target !== document.body &&
        e.target !== document.documentElement
      ) {
        focusWasInside = false;
      }
    };

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key !== "Tab") return;
      if (activeFocusTrapStack[activeFocusTrapStack.length - 1] !== trapId) {
        return;
      }
      const curPanel = panelRef.current;
      if (!curPanel) return;

      const focusables = getFocusableElements(curPanel);
      if (focusables.length === 0) {
        e.preventDefault();
        curPanel.focus({ preventScroll: true });
        return;
      }
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      const active = document.activeElement as HTMLElement | null;

      if (e.shiftKey) {
        if (!active || active === first || !curPanel.contains(active)) {
          e.preventDefault();
          last.focus();
        }
      } else {
        if (!active || active === last || !curPanel.contains(active)) {
          e.preventDefault();
          first.focus();
        }
      }
    };

    document.addEventListener("focusin", onFocusIn, true);
    document.addEventListener("keydown", onKeyDown, true);

    return () => {
      document.removeEventListener("focusin", onFocusIn, true);
      document.removeEventListener("keydown", onKeyDown, true);
      const idx = activeFocusTrapStack.indexOf(trapId);
      if (idx >= 0) {
        activeFocusTrapStack.splice(idx, 1);
      }

      const active = document.activeElement;
      const curPanel = panelRef.current;
      const stayedInside =
        (curPanel !== null && active instanceof Node && curPanel.contains(active)) ||
        (focusWasInside &&
          (active === null ||
            active === document.body ||
            active === document.documentElement));

      if (stayedInside && previousActive && previousActive.isConnected) {
        queueMicrotask(() => {
          if (previousActive.isConnected) {
            previousActive.focus({ preventScroll: true });
          }
        });
      }
    };
  }, [open, panelRef, initialFocusRef]);
}

export interface PopoverProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  anchorRef: React.RefObject<HTMLElement | null>;
  side?: "bottom" | "top" | "right" | "left";
  align?: "start" | "center" | "end";
  sideOffset?: number;
  closeDelay?: number;
  interactive?: boolean;
  className?: string;
  role?: React.AriaRole;
  ariaLabel?: string;
  children: React.ReactNode;
}

export function Popover({
  open,
  onOpenChange,
  anchorRef,
  side = "bottom",
  align = "start",
  sideOffset = 6,
  closeDelay = 0,
  interactive = true,
  className = "",
  role,
  ariaLabel,
  children,
}: PopoverProps) {
  const panelRef = useRef<HTMLDivElement | null>(null);
  const closeTimerRef = useRef<number | null>(null);
  const onOpenChangeRef = useRef(onOpenChange);
  onOpenChangeRef.current = onOpenChange;

  const [resolvedSide, setResolvedSide] = useState(side);

  useOverlayLayer(open, () => onOpenChangeRef.current(false));

  useEffect(() => {
    if (!open) return;
    return registerFloatingLayer(() => onOpenChangeRef.current(false));
  }, [open]);

  useLayoutEffect(() => {
    if (!open || typeof window === "undefined") return;

    const updatePosition = () => {
      const anchor = anchorRef.current;
      const panel = panelRef.current;
      if (!anchor || !panel) return;

      const rect = anchor.getBoundingClientRect();
      const vw = window.innerWidth;
      const vh = window.innerHeight;
      const pad = 8;

      const prevMaxH = panel.style.maxHeight;
      panel.style.maxHeight = "";
      const w = panel.offsetWidth;
      const h = panel.offsetHeight;
      panel.style.maxHeight = prevMaxH;

      let chosenSide = side;
      if (side === "bottom") {
        const spaceBelow = vh - rect.bottom - sideOffset - pad;
        const spaceAbove = rect.top - sideOffset - pad;
        if (h > spaceBelow && spaceAbove > spaceBelow) {
          chosenSide = "top";
        }
      } else if (side === "top") {
        const spaceAbove = rect.top - sideOffset - pad;
        const spaceBelow = vh - rect.bottom - sideOffset - pad;
        if (h > spaceAbove && spaceBelow > spaceAbove) {
          chosenSide = "bottom";
        }
      } else if (side === "right") {
        const spaceRight = vw - rect.right - sideOffset - pad;
        const spaceLeft = rect.left - sideOffset - pad;
        if (w > spaceRight && spaceLeft > spaceRight) {
          chosenSide = "left";
        }
      } else if (side === "left") {
        const spaceLeft = rect.left - sideOffset - pad;
        const spaceRight = vw - rect.right - sideOffset - pad;
        if (w > spaceLeft && spaceRight > spaceLeft) {
          chosenSide = "right";
        }
      }

      let maxH = vh - pad * 2;
      if (chosenSide === "bottom") {
        maxH = Math.max(120, vh - rect.bottom - sideOffset - pad);
      } else if (chosenSide === "top") {
        maxH = Math.max(120, rect.top - sideOffset - pad);
      }
      const effH = Math.min(h, maxH);

      let left = 0;
      let top = 0;
      if (chosenSide === "bottom" || chosenSide === "top") {
        top =
          chosenSide === "bottom"
            ? rect.bottom + sideOffset
            : rect.top - sideOffset - effH;
        if (align === "start") {
          left = rect.left;
        } else if (align === "center") {
          left = rect.left + (rect.width - w) / 2;
        } else {
          left = rect.right - w;
        }
      } else {
        left =
          chosenSide === "right"
            ? rect.right + sideOffset
            : rect.left - sideOffset - w;
        if (align === "start") {
          top = rect.top;
        } else if (align === "center") {
          top = rect.top + (rect.height - effH) / 2;
        } else {
          top = rect.bottom - effH;
        }
      }

      left = Math.max(pad, Math.min(left, vw - w - pad));
      top = Math.max(pad, Math.min(top, vh - effH - pad));

      panel.style.left = `${Math.round(left)}px`;
      panel.style.top = `${Math.round(top)}px`;
      panel.style.maxHeight = `${Math.floor(maxH)}px`;
      panel.style.visibility = "visible";
      setResolvedSide(chosenSide);
    };

    updatePosition();

    const onScroll = (e: Event) => {
      if (e.target instanceof Node && panelRef.current?.contains(e.target)) {
        return;
      }
      updatePosition();
    };

    window.addEventListener("resize", updatePosition);
    window.addEventListener("scroll", onScroll, true);
    return () => {
      window.removeEventListener("resize", updatePosition);
      window.removeEventListener("scroll", onScroll, true);
    };
  }, [open, anchorRef, side, align, sideOffset, children]);

  useEffect(() => {
    if (!open || typeof document === "undefined") return;
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target;
      if (!(target instanceof Node)) return;
      if (panelRef.current?.contains(target)) return;
      if (anchorRef.current?.contains(target)) return;
      onOpenChangeRef.current(false);
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
    };
  }, [open, anchorRef]);

  useEffect(() => {
    if (!open || closeDelay <= 0) return;
    const anchor = anchorRef.current;
    const panel = panelRef.current;

    const clearClose = () => {
      if (closeTimerRef.current !== null) {
        window.clearTimeout(closeTimerRef.current);
        closeTimerRef.current = null;
      }
    };

    const scheduleClose = (e: MouseEvent) => {
      const next = e.relatedTarget;
      if (
        next instanceof Node &&
        (panelRef.current?.contains(next) || anchorRef.current?.contains(next))
      ) {
        return;
      }
      clearClose();
      closeTimerRef.current = window.setTimeout(() => {
        closeTimerRef.current = null;
        onOpenChangeRef.current(false);
      }, closeDelay);
    };

    anchor?.addEventListener("mouseenter", clearClose);
    anchor?.addEventListener("mouseleave", scheduleClose);
    if (interactive) {
      panel?.addEventListener("mouseenter", clearClose);
      panel?.addEventListener("mouseleave", scheduleClose);
    }

    return () => {
      clearClose();
      anchor?.removeEventListener("mouseenter", clearClose);
      anchor?.removeEventListener("mouseleave", scheduleClose);
      if (interactive) {
        panel?.removeEventListener("mouseenter", clearClose);
        panel?.removeEventListener("mouseleave", scheduleClose);
      }
    };
  }, [open, closeDelay, interactive, anchorRef]);

  if (!open || typeof document === "undefined") return null;

  return createPortal(
    <div
      ref={panelRef}
      role={role}
      aria-label={ariaLabel}
      data-side={resolvedSide}
      className={`tcer-popover-panel tcer-dropdown-glass ${className}`.trim()}
      style={
        {
          position: "fixed",
          left: 0,
          top: 0,
          zIndex: 1250,
          overflowY: "auto",
          visibility: "hidden",
          pointerEvents: interactive ? "auto" : "none",
          WebkitAppRegion: "no-drag",
        } as React.CSSProperties
      }
    >
      {children}
    </div>,
    document.body,
  );
}

export interface SkeletonProps {
  width?: number | string;
  height?: number | string;
  radius?: number | string;
  className?: string;
  style?: React.CSSProperties;
}

export function Skeleton({
  width = "100%",
  height = 14,
  radius = 6,
  className = "",
  style,
}: SkeletonProps) {
  return (
    <span
      aria-hidden="true"
      className={`tcer-skeleton ${className}`.trim()}
      style={{
        display: "block",
        width: typeof width === "number" ? `${width}px` : width,
        height: typeof height === "number" ? `${height}px` : height,
        borderRadius: typeof radius === "number" ? `${radius}px` : radius,
        ...style,
      }}
    />
  );
}

export interface SelectOption<T extends string = string> {
  value: T;
  label: string;
  description?: string;
  icon?: React.ReactNode;
  disabled?: boolean;
}

export interface SelectProps<T extends string = string> {
  value: T;
  options: readonly SelectOption<T>[];
  onChange: (value: T) => void;
  placeholder?: string;
  ariaLabel?: string;
  disabled?: boolean;
  className?: string;
  popupClassName?: string;
  id?: string;
}

export function Select<T extends string = string>({
  value,
  options,
  onChange,
  placeholder = "请选择",
  ariaLabel,
  disabled = false,
  className = "",
  popupClassName = "",
  id,
}: SelectProps<T>) {
  const [open, setOpen] = useState(false);
  const [activeIdx, setActiveIdx] = useState(-1);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const popupRef = useRef<HTMLDivElement | null>(null);
  const optionRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const listboxId = useId();

  const selectedOption = options.find((opt) => opt.value === value) ?? null;

  const closePopup = (restoreFocus = false) => {
    setOpen(false);
    if (restoreFocus) {
      queueMicrotask(() => {
        if (triggerRef.current?.isConnected) {
          triggerRef.current.focus({ preventScroll: true });
        }
      });
    }
  };

  useOverlayLayer(open, () => closePopup(true));

  useEffect(() => {
    if (!open) return;
    return registerFloatingLayer(() => setOpen(false));
  }, [open]);

  const openWithInitialIndex = (prefer?: "first" | "last") => {
    if (disabled) return;
    const enabledIndices = options
      .map((opt, idx) => (!opt.disabled ? idx : -1))
      .filter((idx) => idx >= 0);
    if (enabledIndices.length === 0) return;

    if (prefer === "first") {
      setActiveIdx(enabledIndices[0]);
    } else if (prefer === "last") {
      setActiveIdx(enabledIndices[enabledIndices.length - 1]);
    } else {
      const selIdx = options.findIndex(
        (opt) => opt.value === value && !opt.disabled,
      );
      setActiveIdx(selIdx >= 0 ? selIdx : enabledIndices[0]);
    }
    setOpen(true);
  };

  useLayoutEffect(() => {
    if (!open || typeof window === "undefined") return;

    const updatePos = () => {
      const trigger = triggerRef.current;
      const popup = popupRef.current;
      if (!trigger || !popup) return;

      const rect = trigger.getBoundingClientRect();
      const vw = window.innerWidth;
      const vh = window.innerHeight;
      const pad = 8;
      const gap = 4;

      popup.style.minWidth = `${Math.round(rect.width)}px`;
      popup.style.maxHeight = "";
      const w = popup.offsetWidth;
      const h = popup.offsetHeight;

      const spaceBelow = vh - rect.bottom - gap - pad;
      const spaceAbove = rect.top - gap - pad;
      const flipTop = h > spaceBelow && spaceAbove > spaceBelow;
      const maxH = Math.max(
        100,
        Math.min(320, flipTop ? spaceAbove : spaceBelow),
      );
      const effH = Math.min(h, maxH);

      const top = flipTop
        ? Math.max(pad, rect.top - gap - effH)
        : Math.min(vh - effH - pad, rect.bottom + gap);
      const left = Math.max(pad, Math.min(rect.left, vw - w - pad));

      popup.style.left = `${Math.round(left)}px`;
      popup.style.top = `${Math.round(top)}px`;
      popup.style.maxHeight = `${Math.floor(maxH)}px`;
      popup.style.visibility = "visible";
    };

    updatePos();

    const onScroll = (e: Event) => {
      if (e.target instanceof Node && popupRef.current?.contains(e.target)) {
        return;
      }
      updatePos();
    };
    window.addEventListener("resize", updatePos);
    window.addEventListener("scroll", onScroll, true);
    return () => {
      window.removeEventListener("resize", updatePos);
      window.removeEventListener("scroll", onScroll, true);
    };
  }, [open, options.length]);

  useEffect(() => {
    if (!open) return;
    const el = optionRefs.current[activeIdx];
    if (el && typeof el.scrollIntoView === "function") {
      el.scrollIntoView({ block: "nearest" });
    }
  }, [open, activeIdx]);

  useEffect(() => {
    if (!open || typeof document === "undefined") return;

    const enabledIndices = options
      .map((opt, idx) => (!opt.disabled ? idx : -1))
      .filter((idx) => idx >= 0);

    const onPointerDown = (e: PointerEvent) => {
      const target = e.target;
      if (!(target instanceof Node)) return;
      if (popupRef.current?.contains(target)) return;
      if (triggerRef.current?.contains(target)) return;
      setOpen(false);
    };

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === "ArrowDown" && enabledIndices.length > 0) {
        e.preventDefault();
        e.stopPropagation();
        const curPos = enabledIndices.indexOf(activeIdx);
        const nextPos = curPos < 0 ? 0 : (curPos + 1) % enabledIndices.length;
        setActiveIdx(enabledIndices[nextPos]);
      } else if (e.key === "ArrowUp" && enabledIndices.length > 0) {
        e.preventDefault();
        e.stopPropagation();
        const curPos = enabledIndices.indexOf(activeIdx);
        const nextPos =
          curPos <= 0 ? enabledIndices.length - 1 : curPos - 1;
        setActiveIdx(enabledIndices[nextPos]);
      } else if (e.key === "Home" && enabledIndices.length > 0) {
        e.preventDefault();
        e.stopPropagation();
        setActiveIdx(enabledIndices[0]);
      } else if (e.key === "End" && enabledIndices.length > 0) {
        e.preventDefault();
        e.stopPropagation();
        setActiveIdx(enabledIndices[enabledIndices.length - 1]);
      } else if (e.key === "Enter" || e.key === " ") {
        const chosen = options[activeIdx];
        if (chosen && !chosen.disabled) {
          e.preventDefault();
          e.stopPropagation();
          onChange(chosen.value);
          closePopup(true);
        }
      } else if (e.key === "Tab") {
        setOpen(false);
      }
    };

    document.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open, options, activeIdx, onChange]);

  return (
    <>
      <button
        ref={triggerRef}
        id={id}
        type="button"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listboxId : undefined}
        aria-label={ariaLabel}
        disabled={disabled}
        className={`tcer-select-trigger ${open ? "open" : ""} ${className}`.trim()}
        onClick={() => {
          if (open) {
            closePopup(false);
          } else {
            openWithInitialIndex();
          }
        }}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing || e.keyCode === 229) return;
          if (!open && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
            e.preventDefault();
            openWithInitialIndex(e.key === "ArrowUp" ? "last" : "first");
          }
        }}
      >
        <span
          style={{
            display: "inline-flex",
            alignItems: "center",
            gap: 6,
            minWidth: 0,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
          }}
        >
          {selectedOption?.icon && (
            <span style={{ display: "inline-flex", flexShrink: 0 }}>
              {selectedOption.icon}
            </span>
          )}
          <span
            style={{
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
              color: selectedOption ? undefined : "var(--fg-muted)",
            }}
          >
            {selectedOption ? selectedOption.label : placeholder}
          </span>
        </span>
        <ChevronDown
          size={13}
          style={{
            flexShrink: 0,
            opacity: 0.72,
            transform: open ? "rotate(180deg)" : undefined,
            transition: "transform 0.14s ease",
          }}
        />
      </button>

      {open &&
        typeof document !== "undefined" &&
        createPortal(
          <div
            ref={popupRef}
            id={listboxId}
            role="listbox"
            aria-label={ariaLabel}
            className={`tcer-select-popup tcer-dropdown-glass ${popupClassName}`.trim()}
            style={
              {
                position: "fixed",
                left: 0,
                top: 0,
                zIndex: 1260,
                overflowY: "auto",
                visibility: "hidden",
                WebkitAppRegion: "no-drag",
              } as React.CSSProperties
            }
          >
            {options.map((opt, idx) => {
              const isSelected = opt.value === value;
              const isActive = idx === activeIdx;
              return (
                <button
                  key={opt.value}
                  ref={(el) => {
                    optionRefs.current[idx] = el;
                  }}
                  type="button"
                  role="option"
                  aria-selected={isSelected}
                  disabled={opt.disabled}
                  className={`tcer-select-option ${isSelected ? "selected" : ""} ${isActive ? "active" : ""}`.trim()}
                  onMouseEnter={() => {
                    if (!opt.disabled) setActiveIdx(idx);
                  }}
                  onClick={() => {
                    if (opt.disabled) return;
                    onChange(opt.value);
                    closePopup(true);
                  }}
                >
                  <span
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: 7,
                      minWidth: 0,
                      flex: 1,
                    }}
                  >
                    {opt.icon && (
                      <span style={{ display: "inline-flex", flexShrink: 0 }}>
                        {opt.icon}
                      </span>
                    )}
                    <span
                      style={{
                        display: "flex",
                        flexDirection: "column",
                        minWidth: 0,
                        textAlign: "left",
                      }}
                    >
                      <span
                        style={{
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {opt.label}
                      </span>
                      {opt.description && (
                        <span
                          style={{
                            fontSize: 11,
                            color: "var(--fg-muted)",
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {opt.description}
                        </span>
                      )}
                    </span>
                  </span>
                  <span
                    style={{
                      width: 14,
                      display: "inline-flex",
                      alignItems: "center",
                      justifyContent: "center",
                      flexShrink: 0,
                      opacity: isSelected ? 1 : 0,
                    }}
                    aria-hidden="true"
                  >
                    <Check size={13} />
                  </span>
                </button>
              );
            })}
          </div>,
          document.body,
        )}
    </>
  );
}

export interface SwitchProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  ariaLabel?: string;
  disabled?: boolean;
  className?: string;
  id?: string;
}

export function Switch({
  checked,
  onChange,
  ariaLabel,
  disabled = false,
  className = "",
  id,
}: SwitchProps) {
  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      disabled={disabled}
      data-checked={checked ? "true" : "false"}
      className={`tcer-switch ${checked ? "checked" : ""} ${className}`.trim()}
      onClick={() => {
        if (!disabled) onChange(!checked);
      }}
    >
      <span className="tcer-switch-thumb" aria-hidden="true" />
    </button>
  );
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
  const menuRef = useRef<HTMLDivElement | null>(null);
  const itemRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const previousActiveRef = useRef<HTMLElement | null>(null);

  const closeMenu = (restoreFocus = false) => {
    const prev = previousActiveRef.current;
    previousActiveRef.current = null;
    setMenu(null);
    if (restoreFocus && prev && prev.isConnected) {
      queueMicrotask(() => {
        if (prev.isConnected) {
          prev.focus({ preventScroll: true });
        }
      });
    }
  };

  useOverlayLayer(Boolean(menu), () => closeMenu(true));

  useEffect(() => {
    const onMenu = (st: ActiveContextMenuState | null) => {
      if (st) {
        previousActiveRef.current =
          document.activeElement instanceof HTMLElement
            ? document.activeElement
            : null;
        const firstIdx = st.items.findIndex(
          (it) => it.kind !== "divider" && !it.disabled,
        );
        setActiveIndex(firstIdx >= 0 ? firstIdx : 0);
      } else {
        previousActiveRef.current = null;
      }
      setMenu(st);
    };
    ctxMenuListeners.add(onMenu);
    return () => {
      ctxMenuListeners.delete(onMenu);
    };
  }, []);

  useLayoutEffect(() => {
    if (!menu || !menuRef.current || typeof window === "undefined") return;
    const el = menuRef.current;
    const w = el.offsetWidth || 240;
    const h = el.offsetHeight || 220;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const pad = 8;
    const left = Math.max(pad, Math.min(menu.x, vw - w - pad));
    const top = Math.max(pad, Math.min(menu.y, vh - h - pad));
    el.style.left = `${Math.round(left)}px`;
    el.style.top = `${Math.round(top)}px`;
    el.style.visibility = "visible";
  }, [menu]);

  useEffect(() => {
    if (!menu) return;
    const targetBtn = itemRefs.current[activeIndex];
    if (targetBtn && !targetBtn.disabled) {
      targetBtn.focus({ preventScroll: true });
    }
  }, [menu, activeIndex]);

  useEffect(() => {
    if (!menu) return;

    const actionableIndices = menu.items
      .map((it, idx) =>
        it.kind !== "divider" && !it.disabled ? idx : -1,
      )
      .filter((idx) => idx >= 0);

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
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
      } else if (e.key === "Home" && actionableIndices.length > 0) {
        e.preventDefault();
        e.stopPropagation();
        setActiveIndex(actionableIndices[0]);
      } else if (e.key === "End" && actionableIndices.length > 0) {
        e.preventDefault();
        e.stopPropagation();
        setActiveIndex(actionableIndices[actionableIndices.length - 1]);
      } else if (e.key === "Enter" || e.key === " ") {
        const chosen = menu.items[activeIndex];
        if (chosen && chosen.kind !== "divider" && !chosen.disabled) {
          e.preventDefault();
          e.stopPropagation();
          closeMenu(false);
          chosen.onSelect();
        }
      } else if (e.key === "Tab") {
        e.preventDefault();
        closeMenu(true);
      }
    };
    const onScroll = (e: Event) => {
      if (e.target instanceof Node && menuRef.current?.contains(e.target)) {
        return;
      }
      closeMenu(false);
    };
    const onBlurOrResize = () => closeMenu(false);
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("blur", onBlurOrResize);
    window.addEventListener("resize", onBlurOrResize);
    window.addEventListener("scroll", onScroll, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("blur", onBlurOrResize);
      window.removeEventListener("resize", onBlurOrResize);
      window.removeEventListener("scroll", onScroll, true);
    };
  }, [menu, activeIndex]);

  if (!menu || typeof document === "undefined") return null;

  return createPortal(
    <div
      className="tcer-ctx-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) {
          closeMenu(false);
        }
      }}
      onContextMenu={(e) => {
        if (e.target === e.currentTarget) {
          e.preventDefault();
          closeMenu(false);
        }
      }}
    >
      <div
        ref={menuRef}
        className="tcer-ctx-menu tcer-dropdown-glass"
        role="menu"
        style={
          {
            left: menu.x,
            top: menu.y,
            maxHeight: "calc(100vh - 16px)",
            overflowY: "auto",
            visibility: "hidden",
            WebkitAppRegion: "no-drag",
          } as React.CSSProperties
        }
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
              ref={(el) => {
                itemRefs.current[idx] = el;
              }}
              type="button"
              role="menuitem"
              tabIndex={isFocused && !item.disabled ? 0 : -1}
              disabled={item.disabled}
              className={`tcer-ctx-item ${toneClass} ${isFocused ? "active" : ""}`.trim()}
              onMouseEnter={() => {
                if (!item.disabled) setActiveIndex(idx);
              }}
              onClick={(e) => {
                e.stopPropagation();
                if (item.disabled) return;
                closeMenu(false);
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
    </div>,
    document.body,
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
  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
    };
  }, []);

  const handleCopy = async (e: React.MouseEvent) => {
    e.stopPropagation();
    const finish = () => {
      setCopied(true);
      notifyToast(
        toastMessage ||
          (label && label !== "复制" ? `已${label}` : "已复制到剪贴板"),
        "success",
      );
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
      timerRef.current = window.setTimeout(() => {
        timerRef.current = null;
        setCopied(false);
      }, 1600);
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
      <span style={{ display: "inline-grid", placeItems: "center" }}>
        <span
          style={{
            gridArea: "1 / 1",
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
            gap: 4,
            visibility: copied ? "hidden" : "visible",
          }}
          aria-hidden={copied}
        >
          {label}
        </span>
        <span
          style={{
            gridArea: "1 / 1",
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
            gap: 4,
            visibility: copied ? "visible" : "hidden",
          }}
          aria-hidden={!copied}
        >
          <Check size={12} />
          <span>{copiedLabel}</span>
        </span>
      </span>
    </button>
  );
}

interface ErrorBoundaryState {
  error: Error | null;
  componentStack: string;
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
    this.state = { error: null, componentStack: "" };
  }

  static getDerivedStateFromError(error: Error): Partial<ErrorBoundaryState> {
    return { error };
  }

  componentDidCatch(_error: Error, info: React.ErrorInfo) {
    if (info.componentStack) {
      this.setState({ componentStack: info.componentStack });
    }
  }

  componentDidUpdate(prevProps: ErrorBoundaryProps) {
    if (this.state.error && prevProps.resetKey !== this.props.resetKey) {
      this.setState({ error: null, componentStack: "" });
    }
  }

  private buildDiagnosticReport(): string {
    const err = this.state.error;
    const lines = [
      "TCER 离线异常诊断报告",
      `时间: ${new Date().toISOString()}`,
      `异常: ${err?.name || "Error"}: ${err?.message || "未知异常"}`,
    ];
    if (typeof window !== "undefined") {
      lines.push(`视图路径: ${window.location.pathname}${window.location.hash}`);
    }
    if (err?.stack) {
      lines.push("", "调用堆栈:", err.stack);
    }
    if (this.state.componentStack) {
      lines.push("", "组件堆栈:", this.state.componentStack.trim());
    }
    return lines.join("\n");
  }

  render() {
    if (this.state.error) {
      const diagText = this.buildDiagnosticReport();
      return (
        <div
          className="card"
          role="alert"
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
              whiteSpace: "pre-wrap",
              wordBreak: "break-word",
            }}
          >
            {this.state.error.message}
          </div>
          {(this.state.error.stack || this.state.componentStack) && (
            <details style={{ marginBottom: 14 }}>
              <summary
                style={{
                  cursor: "pointer",
                  fontSize: 12,
                  color: "var(--fg-muted)",
                  userSelect: "none",
                }}
              >
                展开离线诊断堆栈
              </summary>
              <pre
                className="tcer-mono"
                style={{
                  marginTop: 8,
                  padding: "10px 12px",
                  borderRadius: 6,
                  background: "rgba(0, 0, 0, 0.35)",
                  border: "1px solid var(--border-subtle)",
                  fontSize: 11,
                  color: "var(--fg-secondary)",
                  overflowX: "auto",
                  maxHeight: 220,
                  whiteSpace: "pre-wrap",
                  wordBreak: "break-all",
                }}
              >
                {diagText}
              </pre>
            </details>
          )}
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => this.setState({ error: null, componentStack: "" })}
            >
              重试渲染
            </button>
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => {
                void copyToClipboardToast(diagText, "已复制离线诊断堆栈");
              }}
            >
              复制离线诊断堆栈
            </button>
            <button
              type="button"
              className="btn btn-sm btn-primary"
              onClick={() => {
                if (typeof window !== "undefined") {
                  window.location.reload();
                }
              }}
            >
              重新加载界面
            </button>
          </div>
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

export interface EmptyStateProps {
  title: string;
  description?: string;
  action?: React.ReactNode;
  size?: "compact" | "default";
  icon?: React.ReactNode;
}

export function EmptyState({
  title,
  description,
  action,
  size = "default",
  icon,
}: EmptyStateProps) {
  const compact = size === "compact";
  return (
    <div
      style={{
        padding: compact ? "28px 16px" : "72px 24px",
        textAlign: "center",
        color: "var(--fg-secondary)",
      }}
    >
      {icon && (
        <div
          style={{
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
            color: "var(--fg-muted)",
            marginBottom: compact ? 8 : 12,
          }}
        >
          {icon}
        </div>
      )}
      <div
        style={{
          fontSize: compact ? 14 : 18,
          fontWeight: 600,
          letterSpacing: "-0.02em",
          color: "var(--fg-white)",
          marginBottom: compact ? 6 : 8,
        }}
      >
        {title}
      </div>
      {description && (
        <div
          style={{
            fontSize: compact ? 12 : 12.5,
            maxWidth: compact ? 360 : 420,
            margin: compact ? "0 auto 12px" : "0 auto 18px",
            color: "var(--fg-muted)",
          }}
        >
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

export interface ModalProps {
  open: boolean;
  title: React.ReactNode;
  large?: boolean;
  role?: "dialog" | "alertdialog";
  initialFocusRef?: React.RefObject<HTMLElement | null>;
  className?: string;
  onClose: () => void;
  footer?: React.ReactNode;
  children: React.ReactNode;
}

export function Modal({
  open,
  title,
  large = false,
  role = "dialog",
  initialFocusRef,
  className = "",
  onClose,
  footer,
  children,
}: ModalProps) {
  const panelRef = useRef<HTMLDivElement | null>(null);
  const mouseDownOnBackdropRef = useRef(false);
  const titleId = useId();

  useOverlayLayer(open, onClose);
  useFocusTrap(open, panelRef, initialFocusRef);

  useEffect(() => {
    if (open) {
      dismissAllFloatingLayers();
    }
  }, [open]);

  if (!open || typeof document === "undefined") return null;
  return createPortal(
    <div
      className="modal-backdrop tcer-dialog-backdrop"
      onMouseDown={(e) => {
        mouseDownOnBackdropRef.current = e.target === e.currentTarget;
      }}
      onClick={(e) => {
        if (mouseDownOnBackdropRef.current && e.target === e.currentTarget) {
          onClose();
        }
        mouseDownOnBackdropRef.current = false;
      }}
    >
      <div
        ref={panelRef}
        role={role}
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        className={`modal-panel tcer-dialog-glass ${large ? "modal-panel-lg" : ""} ${className}`.trim()}
        style={{ outline: "none" }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <div id={titleId} className="modal-title">
            {title}
          </div>
          <button
            type="button"
            className="icon-btn"
            aria-label="关闭"
            onClick={onClose}
          >
            <X size={15} />
          </button>
        </div>
        <div className="modal-body">{children}</div>
        {footer && <div className="modal-footer">{footer}</div>}
      </div>
    </div>,
    document.body,
  );
}

export interface DrawerProps {
  open: boolean;
  title: React.ReactNode;
  initialFocusRef?: React.RefObject<HTMLElement | null>;
  className?: string;
  onClose: () => void;
  children: React.ReactNode;
}

export function Drawer({
  open,
  title,
  initialFocusRef,
  className = "",
  onClose,
  children,
}: DrawerProps) {
  const panelRef = useRef<HTMLDivElement | null>(null);
  const mouseDownOnBackdropRef = useRef(false);
  const titleId = useId();

  useOverlayLayer(open, onClose);
  useFocusTrap(open, panelRef, initialFocusRef);

  useEffect(() => {
    if (open) {
      dismissAllFloatingLayers();
    }
  }, [open]);

  if (!open || typeof document === "undefined") return null;
  return createPortal(
    <div
      className="drawer-backdrop tcer-dialog-backdrop"
      onMouseDown={(e) => {
        mouseDownOnBackdropRef.current = e.target === e.currentTarget;
      }}
      onClick={(e) => {
        if (mouseDownOnBackdropRef.current && e.target === e.currentTarget) {
          onClose();
        }
        mouseDownOnBackdropRef.current = false;
      }}
    >
      <div
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        className={`drawer-panel tcer-dialog-glass ${className}`.trim()}
        style={{ outline: "none" }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <div id={titleId} className="modal-title">
            {title}
          </div>
          <button
            type="button"
            className="icon-btn"
            aria-label="关闭"
            onClick={onClose}
          >
            <X size={15} />
          </button>
        </div>
        <div className="modal-body">{children}</div>
      </div>
    </div>,
    document.body,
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
          {lang ? `${lang} ${codeLines.length} 行` : `代码片段 ${codeLines.length} 行`}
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
      /(`[^`]+`|\*\*[^\s*](?:[^*\n]*[^\s*])?\*\*|~~[^\s~](?:[^~\n]*[^\s~])?~~|\*[^\s*](?:[^*\n]*[^\s*])?\*|\[[^\]]+\]\(https?:\/\/[^\s)]+\))/g,
    );
    return parts.map((part, idx) => {
      if (part.startsWith("`") && part.endsWith("`") && part.length >= 2) {
        return <code key={idx}>{part.slice(1, -1)}</code>;
      }
      if (part.startsWith("**") && part.endsWith("**") && part.length >= 4) {
        return <strong key={idx}>{part.slice(2, -2)}</strong>;
      }
      if (part.startsWith("~~") && part.endsWith("~~") && part.length >= 4) {
        return <del key={idx}>{part.slice(2, -2)}</del>;
      }
      if (
        part.startsWith("*") &&
        part.endsWith("*") &&
        !part.startsWith("**") &&
        part.length >= 3
      ) {
        return <em key={idx}>{part.slice(1, -1)}</em>;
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

    // 6. Unordered Lists & GFM Task Lists (`- [ ]` / `- [x]`)
    if (/^\s*[-*+]\s+/.test(ln)) {
      const items: React.ReactNode[] = [];
      while (i < lines.length && /^\s*[-*+]\s+/.test(lines[i])) {
        const cleaned = lines[i].replace(/^\s*[-*+]\s+/, "");
        const taskMatch = /^\[([ xX])\]\s+(.*)$/.exec(cleaned);
        if (taskMatch) {
          const checked = taskMatch[1].toLowerCase() === "x";
          items.push(
            <li
              key={i}
              className="md-task-item"
              style={{
                listStyle: "none",
                display: "flex",
                alignItems: "flex-start",
                gap: 7,
                marginLeft: -16,
              }}
            >
              <input
                type="checkbox"
                checked={checked}
                readOnly
                tabIndex={-1}
                aria-label={checked ? "已完成任务" : "未完成任务"}
                style={{
                  marginTop: 3,
                  pointerEvents: "none",
                  flexShrink: 0,
                }}
              />
              <span
                style={
                  checked
                    ? {
                        textDecoration: "line-through",
                        color: "var(--fg-muted)",
                      }
                    : undefined
                }
              >
                {renderInline(taskMatch[2])}
              </span>
            </li>,
          );
        } else {
          items.push(<li key={i}>{renderInline(cleaned)}</li>);
        }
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

type TooltipSide = "top" | "bottom" | "left" | "right";

function looksLikeFilePath(text: string): boolean {
  const s = text.trim();
  if (s.length < 10) return false;
  if (/^https?:\/\//i.test(s)) return false;
  if (/^(?:~\/|\/|[A-Za-z]:[\\/])/.test(s) && /[\\/]/.test(s)) return true;
  if (!/\s/.test(s) && (s.match(/[\\/]/g) || []).length >= 2) return true;
  return false;
}

function renderTooltipTextLine(line: string): React.ReactNode {
  if (!looksLikeFilePath(line)) {
    return line;
  }
  const tokens = line.split(/([\\/])/g);
  return (
    <span
      className="tcer-mono"
      style={{ overflowWrap: "break-word", wordBreak: "normal" }}
    >
      {tokens.map((tok, idx) =>
        tok === "/" || tok === "\\" ? (
          <React.Fragment key={idx}>
            {tok}
            <wbr />
          </React.Fragment>
        ) : (
          <React.Fragment key={idx}>{tok}</React.Fragment>
        ),
      )}
    </span>
  );
}

function parseTipSide(el: Element): TooltipSide | null {
  const raw = (el.getAttribute("data-tip-side") || "").trim().toLowerCase();
  if (raw === "top" || raw === "bottom" || raw === "left" || raw === "right") {
    return raw;
  }
  return null;
}

function elementMatchesFocusVisible(el: Element): boolean {
  try {
    return el.matches(":focus-visible");
  } catch {
    return false;
  }
}

const stashedTitleMap = new WeakMap<Element, string>();

/**
 * Global T3-style dark client TooltipHost.
 * Temporarily stashes native `title` in a WeakMap while hovered/focused and
 * restores it immediately on hide so React updates stay fresh and accessible
 * names are never permanently stripped.
 */
export function TooltipHost() {
  const tooltipId = useId();
  const [tip, setTip] = useState<{
    text: string;
    anchorRect: DOMRect;
    preferredSide: TooltipSide | null;
  } | null>(null);
  const tipRef = useRef<HTMLDivElement | null>(null);
  const activeElRef = useRef<Element | null>(null);
  const describedElRef = useRef<Element | null>(null);
  const triggerRef = useRef<"hover" | "focus" | null>(null);
  const isVisibleRef = useRef(false);
  const openTimerRef = useRef<number | null>(null);
  const lastClosedAtRef = useRef<number>(0);

  useEffect(() => {
    const clearTimer = () => {
      if (openTimerRef.current !== null) {
        window.clearTimeout(openTimerRef.current);
        openTimerRef.current = null;
      }
    };

    const removeDescribedBy = (el: Element | null) => {
      if (!el) return;
      const cur = (el.getAttribute("aria-describedby") || "").trim();
      if (!cur) return;
      const next = cur
        .split(/\s+/)
        .filter((tok) => tok && tok !== tooltipId)
        .join(" ");
      if (next) {
        el.setAttribute("aria-describedby", next);
      } else {
        el.removeAttribute("aria-describedby");
      }
    };

    const attachDescribedBy = (el: Element) => {
      if (describedElRef.current && describedElRef.current !== el) {
        removeDescribedBy(describedElRef.current);
      }
      const cur = (el.getAttribute("aria-describedby") || "").trim();
      const tokens = cur ? cur.split(/\s+/) : [];
      if (!tokens.includes(tooltipId)) {
        tokens.push(tooltipId);
        el.setAttribute("aria-describedby", tokens.join(" "));
      }
      describedElRef.current = el;
    };

    const restoreStashedTitle = (el: Element | null) => {
      if (!el) return;
      if (stashedTitleMap.has(el)) {
        const saved = stashedTitleMap.get(el);
        stashedTitleMap.delete(el);
        if (saved !== undefined && !el.hasAttribute("title")) {
          el.setAttribute("title", saved);
        }
      }
    };

    const hide = () => {
      clearTimer();
      const prevEl = activeElRef.current;
      if (prevEl) {
        restoreStashedTitle(prevEl);
        activeElRef.current = null;
      }
      if (describedElRef.current) {
        removeDescribedBy(describedElRef.current);
        describedElRef.current = null;
      }
      if (isVisibleRef.current) {
        lastClosedAtRef.current = Date.now();
        isVisibleRef.current = false;
      }
      triggerRef.current = null;
      setTip(null);
    };

    const findTipTarget = (start: EventTarget | null): Element | null => {
      if (!(start instanceof Element)) return null;
      let cur: Element | null = start;
      while (cur) {
        if (
          cur.hasAttribute("title") ||
          cur.hasAttribute("data-tcer-tip") ||
          stashedTitleMap.has(cur)
        ) {
          return cur;
        }
        cur = cur.parentElement;
      }
      return null;
    };

    const readAndStashTitle = (el: Element): string => {
      if (el.hasAttribute("title")) {
        const raw = (el.getAttribute("title") || "").trim();
        if (raw) {
          stashedTitleMap.set(el, raw);
          el.removeAttribute("title");
        }
        return raw;
      }
      const stashed = stashedTitleMap.get(el);
      if (stashed !== undefined) {
        return stashed;
      }
      return (el.getAttribute("data-tcer-tip") || "").trim();
    };

    const showForElement = (el: Element, text: string) => {
      const rect = el.getBoundingClientRect();
      if (rect.width === 0 && rect.height === 0) return;
      isVisibleRef.current = true;
      attachDescribedBy(el);
      setTip({
        text,
        anchorRect: rect,
        preferredSide: parseTipSide(el),
      });
    };

    const onMouseOver = (e: MouseEvent) => {
      const target = findTipTarget(e.target);
      if (!target) {
        if (activeElRef.current && triggerRef.current === "hover") {
          hide();
        }
        return;
      }
      if (target === activeElRef.current) return;

      const wasVisible = isVisibleRef.current;
      if (activeElRef.current) {
        restoreStashedTitle(activeElRef.current);
        if (describedElRef.current) {
          removeDescribedBy(describedElRef.current);
          describedElRef.current = null;
        }
        if (wasVisible) {
          lastClosedAtRef.current = Date.now();
        }
      }
      clearTimer();

      const text = readAndStashTitle(target);
      if (!text) {
        activeElRef.current = null;
        isVisibleRef.current = false;
        triggerRef.current = null;
        setTip(null);
        return;
      }

      activeElRef.current = target;
      triggerRef.current = "hover";
      const isWarm =
        wasVisible ||
        (lastClosedAtRef.current > 0 &&
          Date.now() - lastClosedAtRef.current < 400);

      if (isWarm) {
        showForElement(target, text);
      } else {
        openTimerRef.current = window.setTimeout(() => {
          openTimerRef.current = null;
          if (activeElRef.current === target && document.contains(target)) {
            showForElement(target, text);
          }
        }, 260);
      }
    };

    const onMouseOut = (e: MouseEvent) => {
      const cur = activeElRef.current;
      if (!cur || triggerRef.current !== "hover") return;
      const next = e.relatedTarget instanceof Element ? e.relatedTarget : null;
      if (next && cur.contains(next)) return;
      hide();
    };

    const onFocusIn = (e: FocusEvent) => {
      if (!(e.target instanceof Element)) return;
      if (!elementMatchesFocusVisible(e.target)) return;
      const target = findTipTarget(e.target);
      if (!target) return;
      if (activeElRef.current && activeElRef.current !== target) {
        restoreStashedTitle(activeElRef.current);
      }
      clearTimer();
      const text = readAndStashTitle(target);
      if (!text) return;
      activeElRef.current = target;
      triggerRef.current = "focus";
      showForElement(target, text);
    };

    const onFocusOut = (e: FocusEvent) => {
      if (triggerRef.current !== "focus") return;
      const cur = activeElRef.current;
      const next = e.relatedTarget instanceof Node ? e.relatedTarget : null;
      if (cur && next && cur.contains(next)) return;
      hide();
    };

    const onScroll = () => {
      if (triggerRef.current !== "focus") {
        hide();
      }
    };

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === "Escape") hide();
    };

    document.addEventListener("mouseover", onMouseOver, true);
    document.addEventListener("mouseout", onMouseOut, true);
    document.addEventListener("focusin", onFocusIn, true);
    document.addEventListener("focusout", onFocusOut, true);
    document.addEventListener("pointerdown", hide, true);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("blur", hide);
    window.addEventListener("resize", hide);
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      hide();
      document.removeEventListener("mouseover", onMouseOver, true);
      document.removeEventListener("mouseout", onMouseOut, true);
      document.removeEventListener("focusin", onFocusIn, true);
      document.removeEventListener("focusout", onFocusOut, true);
      document.removeEventListener("pointerdown", hide, true);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("blur", hide);
      window.removeEventListener("resize", hide);
      window.removeEventListener("keydown", onKeyDown, true);
    };
  }, [tooltipId]);

  useLayoutEffect(() => {
    if (!tip || !tipRef.current || typeof window === "undefined") return;
    const el = tipRef.current;
    const w = el.offsetWidth;
    const h = el.offsetHeight;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const pad = 10;
    const gap = 8;
    const rect = tip.anchorRect;

    let side: TooltipSide =
      tip.preferredSide ?? (rect.top > 72 ? "top" : "bottom");
    let left = 0;
    let top = 0;

    if (side === "right") {
      left = rect.right + gap;
      if (left + w > vw - pad && rect.left - gap - w >= pad) {
        side = "left";
        left = rect.left - w - gap;
      }
      top = rect.top + (rect.height - h) / 2;
    } else if (side === "left") {
      left = rect.left - w - gap;
      if (left < pad && rect.right + gap + w <= vw - pad) {
        side = "right";
        left = rect.right + gap;
      }
      top = rect.top + (rect.height - h) / 2;
    } else if (side === "top") {
      top = rect.top - h - gap;
      if (top < pad && rect.bottom + gap + h <= vh - pad) {
        side = "bottom";
        top = rect.bottom + gap;
      }
      left = rect.left + (rect.width - w) / 2;
    } else {
      top = rect.bottom + gap;
      if (top + h > vh - pad && rect.top - gap - h >= pad) {
        side = "top";
        top = rect.top - h - gap;
      }
      left = rect.left + (rect.width - w) / 2;
    }

    left = Math.max(pad, Math.min(left, vw - w - pad));
    top = Math.max(pad, Math.min(top, vh - h - pad));

    el.setAttribute("data-side", side);
    el.style.left = `${Math.round(left)}px`;
    el.style.top = `${Math.round(top)}px`;
    el.style.visibility = "visible";
    el.style.opacity = "1";
    el.style.transform = "translate(0, 0)";
  }, [tip]);

  if (!tip || typeof document === "undefined") return null;

  const lines = tip.text.split("\n").filter((l) => l.length > 0);

  return createPortal(
    <div
      ref={tipRef}
      id={tooltipId}
      role="tooltip"
      className="tcer-tooltip"
      style={{
        position: "fixed",
        left: 0,
        top: 0,
        visibility: "hidden",
        opacity: 0,
      }}
    >
      {lines.length <= 1 ? (
        <span>{renderTooltipTextLine(tip.text)}</span>
      ) : (
        <div className="tcer-tooltip-lines">
          <div className="tcer-tooltip-head">
            {renderTooltipTextLine(lines[0])}
          </div>
          {lines.slice(1).map((line, i) => (
            <div key={i} className="tcer-tooltip-sub">
              {renderTooltipTextLine(line)}
            </div>
          ))}
        </div>
      )}
    </div>,
    document.body,
  );
}

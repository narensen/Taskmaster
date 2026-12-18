// What floats above the page: toasts (some with Undo), the right-click menu, the bottom
// sheet, and a small
// bus that lets any part of a run hand a chip to the composer or a file to the preview.

import { useCallback, useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import * as Menu from "@radix-ui/react-dropdown-menu";
import { Toaster, toast as sonner } from "sonner";
import { useSheetSwipe } from "./shell/useSheetSwipe";

// A tiny store helper.
function store<T>(initial: T) {
  let value = initial;
  const listeners = new Set<() => void>();
  return {
    get: () => value,
    set: (next: T) => {
      value = next;
      listeners.forEach((l) => l());
    },
    use: () =>
      useSyncExternalStore(
        (l) => {
          listeners.add(l);
          return () => listeners.delete(l);
        },
        () => value,
      ),
  };
}

// Toasts, on Sonner. Calm and short: a line, an optional detail, and Undo where a change
// can be taken back.

export interface ToastOptions {
  action?: { label: string; run: () => void };
}

export function toast(text: string, detail?: string, ms = 6000, options: ToastOptions = {}) {
  sonner(text, {
    description: detail,
    duration: ms,
    action: options.action ? { label: options.action.label, onClick: options.action.run } : undefined,
  });
}

interface Undo {
  id: string | number;
  run: () => void;
  until: number;
}
let undos: Undo[] = [];

/**
 * A change that can be taken back for five seconds, by the button or Command-Z. This is
 * used instead of a confirm dialog: the change happens at once and Undo reverses it.
 */
export function undoable(text: string, undo: () => void, ms = 5000, detail?: string) {
  const entry: Undo = { id: 0, run: undo, until: Date.now() + ms };
  entry.id = sonner(text, {
    description: detail,
    duration: ms,
    action: {
      label: "Undo",
      onClick: () => {
        undos = undos.filter((u) => u !== entry);
        undo();
      },
    },
    onDismiss: () => (undos = undos.filter((u) => u !== entry)),
    onAutoClose: () => (undos = undos.filter((u) => u !== entry)),
  });
  undos.push(entry);
}

export function dismiss(id: string | number) {
  sonner.dismiss(id);
}

/** Run the newest Undo still on screen. True when there was one. */
export function undoLatest(): boolean {
  const live = undos.filter((u) => u.until > Date.now());
  const last = live[live.length - 1];
  if (!last) return false;
  undos = undos.filter((u) => u !== last);
  last.run();
  sonner.dismiss(last.id);
  return true;
}

export function Toasts({ theme }: { theme: "dark" | "light" }) {
  return (
    <Toaster
      theme={theme}
      position="bottom-right"
      visibleToasts={4}
      gap={8}
      offset={16}
      toastOptions={{
        unstyled: true,
        classNames: {
          toast: "toast",
          title: "toast-title",
          description: "toast-detail",
          actionButton: "toast-action",
          cancelButton: "toast-action",
          closeButton: "toast-x",
        },
      }}
    />
  );
}

// The right-click menu, on Radix: a menu opened at the pointer, with submenus, typeahead
// and arrow keys.

export interface MenuItem {
  label: string;
  run?: () => void;
  items?: MenuItem[];
  disabled?: boolean;
  hint?: string;
}

interface MenuState {
  x: number;
  y: number;
  items: MenuItem[];
  n: number;
}

const menu = store<MenuState | null>(null);
let menuN = 0;

export function openMenu(x: number, y: number, items: MenuItem[]) {
  menu.set({ x, y, items, n: ++menuN });
}

export function closeMenu() {
  menu.set(null);
}

function MenuItems({ items }: { items: MenuItem[] }) {
  return (
    <>
      {items.map((item) =>
        item.items ? (
          <Menu.Sub key={item.label}>
            <Menu.SubTrigger className="menu-item" disabled={item.disabled}>
              <span>{item.label}</span>
              <span className="muted">›</span>
            </Menu.SubTrigger>
            <Menu.Portal>
              <Menu.SubContent className="menu" sideOffset={4} collisionPadding={8}>
                <MenuItems items={item.items} />
              </Menu.SubContent>
            </Menu.Portal>
          </Menu.Sub>
        ) : (
          <Menu.Item key={item.label} className="menu-item" disabled={item.disabled} onSelect={() => item.run?.()}>
            <span>{item.label}</span>
            {item.hint && <span className="muted small">{item.hint}</span>}
          </Menu.Item>
        ),
      )}
    </>
  );
}

export function ContextMenu() {
  const state = menu.use();
  return (
    <Menu.Root key={state?.n ?? 0} open={!!state} onOpenChange={(open) => !open && closeMenu()} modal={false}>
      <Menu.Trigger asChild>
        <span aria-hidden className="menu-anchor" style={{ left: state?.x ?? 0, top: state?.y ?? 0 }} />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Content className="menu" align="start" sideOffset={2} collisionPadding={8} loop>
          {state && <MenuItems items={state.items} />}
        </Menu.Content>
      </Menu.Portal>
    </Menu.Root>
  );
}

// The bus.

export interface Chip {
  kind: "file" | "page" | "agent" | "key" | "pr" | "skill" | "cite" | "search" | "attachment";
  label: string;
  /** What the chip stands for when the message is sent or copied. */
  value: string;
  /** For a file: a line; for a pr or search result: the address. */
  line?: number;
  url?: string;
  /** Who a cite or skill is for. */
  to?: string;
  comment?: string;
  thumb?: string;
  bytes?: number;
}

type Handler<T> = (value: T) => void;
const handlers = new Map<string, Set<Handler<unknown>>>();

export function emit<T>(name: string, value: T) {
  handlers.get(name)?.forEach((h) => h(value));
}

export function useOn<T>(name: string, handler: Handler<T>) {
  const latest = useRef(handler);
  latest.current = handler;
  useEffect(() => {
    const h: Handler<unknown> = (v) => latest.current(v as T);
    if (!handlers.has(name)) handlers.set(name, new Set());
    handlers.get(name)!.add(h);
    return () => {
      handlers.get(name)!.delete(h);
    };
  }, [name]);
}

export function Sheet({
  open,
  onClose,
  onReturnFocus,
  children,
}: {
  open: boolean;
  onClose: () => void;
  onReturnFocus?: () => void;
  children: ReactNode;
}) {
  const previous = useRef<Element | null>(null);
  const [sheet, setSheet] = useState<HTMLDivElement | null>(null);
  const [backdrop, setBackdrop] = useState<HTMLDivElement | null>(null);
  const sheetRef = useCallback((el: HTMLDivElement | null) => setSheet(el), []);
  const backdropRef = useCallback((el: HTMLDivElement | null) => setBackdrop(el), []);
  useSheetSwipe({ open, panel: sheet, backdrop, onClose });
  useEffect(() => {
    if (open) previous.current = document.activeElement;
  }, [open]);
  return (
    <Dialog.Root open={open} onOpenChange={(next) => { if (!next) onClose(); }}>
      <Dialog.Portal container={document.querySelector(".shell")}>
        <Dialog.Overlay ref={backdropRef} className="sheet-back">
          <Dialog.Content ref={sheetRef} className="sheet" aria-describedby={undefined} onCloseAutoFocus={(event) => {
            event.preventDefault();
            if (onReturnFocus) onReturnFocus();
            else if (previous.current instanceof HTMLElement) previous.current.focus();
          }}>
            <Dialog.Title className="sr-only">Run tools</Dialog.Title>
            <Dialog.Close className="sheet-grip" aria-label="Close panel" />
            {children}
          </Dialog.Content>
        </Dialog.Overlay>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

export interface ConfirmOptions {
  title: string;
  body?: string;
  confirmLabel?: string;
  cancelLabel?: string;
  danger?: boolean;
}

interface ConfirmRequest extends ConfirmOptions {
  resolve: (ok: boolean) => void;
}

const confirmListeners = new Set<(req: ConfirmRequest | null) => void>();
let activeConfirm: ConfirmRequest | null = null;

function setConfirm(req: ConfirmRequest | null) {
  activeConfirm = req;
  for (const fn of confirmListeners) fn(req);
}

/** Custom monochrome Taskmaster confirmation modal (never uses browser/OS native alert dialogs). */
export function confirmDialog(options: ConfirmOptions): Promise<boolean> {
  if (activeConfirm) {
    activeConfirm.resolve(false);
  }
  return new Promise<boolean>((resolve) => {
    setConfirm({ ...options, resolve });
  });
}

/** How long the confirm exit runs. Matches `--t-base`, or `--t-fast` when motion is reduced. */
function confirmExitMs(): number {
  if (document.querySelector(".shell")?.classList.contains("no-motion")) return 0;
  const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const name = reduced ? "--t-fast" : "--t-base";
  const n = parseFloat(getComputedStyle(document.documentElement).getPropertyValue(name));
  return Number.isFinite(n) ? n : reduced ? 120 : 200;
}

export function ConfirmDialog() {
  const [req, setReq] = useState<ConfirmRequest | null>(activeConfirm);
  const [view, setView] = useState<ConfirmRequest | null>(activeConfirm);
  const [ending, setEnding] = useState(false);
  const viewRef = useRef(view);
  viewRef.current = view;

  useEffect(() => {
    confirmListeners.add(setReq);
    return () => {
      confirmListeners.delete(setReq);
    };
  }, []);

  useEffect(() => {
    if (req) {
      setView(req);
      setEnding(false);
      return;
    }
    if (!viewRef.current) return;
    setEnding(true);
    const t = window.setTimeout(() => {
      setView(null);
      setEnding(false);
    }, confirmExitMs());
    return () => window.clearTimeout(t);
  }, [req]);

  useEffect(() => {
    if (!req) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        req.resolve(false);
        setConfirm(null);
      } else if (e.key === "Enter") {
        e.preventDefault();
        req.resolve(true);
        setConfirm(null);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [req]);

  if (!view) return null;

  const close = (ok: boolean) => {
    if (!req || ending) return;
    req.resolve(ok);
    setConfirm(null);
  };

  return (
    <div
      className="tm-confirm-backdrop"
      data-ending-style={ending ? "" : undefined}
      onClick={() => close(false)}
    >
      <div
        className="tm-confirm-card"
        data-ending-style={ending ? "" : undefined}
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="tm-confirm-title"
        onClick={(e) => e.stopPropagation()}
      >
        <h3 id="tm-confirm-title" className="tm-confirm-title">
          {view.title}
        </h3>
        {view.body && <p className="tm-confirm-body">{view.body}</p>}
        <div className="tm-confirm-actions">
          <button type="button" className="ghost small" onClick={() => close(false)}>
            {view.cancelLabel ?? "Cancel"}
          </button>
          <button
            type="button"
            className={`small ${view.danger ? "tm-confirm-danger" : "primary"}`}
            autoFocus
            onClick={() => close(true)}
          >
            {view.confirmLabel ?? "Confirm"}
          </button>
        </div>
      </div>
    </div>
  );
}

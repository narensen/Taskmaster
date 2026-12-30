// The desktop app (desktop/src-tauri) opens this same web app and adds a few commands.
// In a browser none of this exists and these return null.

interface TauriGlobal {
  core: { invoke: <T>(command: string, args?: Record<string, unknown>) => Promise<T> };
  event?: { listen: <T>(name: string, cb: (event: { payload: T }) => void) => Promise<() => void> };
}

export interface UpdateProgress {
  downloaded: number;
  /** Null when the server did not say how large the download is. */
  total: number | null;
}

export interface AvailableUpdate {
  version: string;
  current: string;
  date: string | null;
  notes: string | null;
  ready?: boolean;
}

function tauri(): TauriGlobal | null {
  return (window as unknown as { __TAURI__?: TauriGlobal }).__TAURI__ ?? null;
}

export function isDesktop(): boolean {
  return tauri() !== null;
}

export async function appVersion(): Promise<string | null> {
  const t = tauri();
  return t ? t.core.invoke<string>("app_version") : null;
}

/** The newer release on GitHub, or null when this is the newest. */
export async function checkForUpdate(): Promise<AvailableUpdate | null> {
  const t = tauri();
  if (!t) return null;
  return t.core.invoke<AvailableUpdate | null>("check_update");
}

/** An update already discovered or prepared in the background by the desktop app, or null. */
export async function getPendingUpdate(): Promise<AvailableUpdate | null> {
  const t = tauri();
  if (!t) return null;
  return t.core.invoke<AvailableUpdate | null>("get_pending_update").catch(() => null);
}

/** Whether the desktop app checks for updates automatically, or null when unsupported. */
export async function getAutoUpdate(): Promise<boolean | null> {
  const t = tauri();
  if (!t) return null;
  return t.core.invoke<boolean>("get_auto_update").catch(() => null);
}

/** Toggle desktop automatic update checks, or null when unsupported. */
export async function setAutoUpdate(enabled: boolean): Promise<boolean | null> {
  const t = tauri();
  if (!t) return null;
  return t.core.invoke<boolean>("set_auto_update", { enabled }).catch(() => null);
}

/** Subscribe to background update-available events from the desktop app. */
export async function onUpdateAvailable(cb: (info: AvailableUpdate) => void): Promise<() => void> {
  const t = tauri();
  if (!t?.event) return () => {};
  return t.event.listen<AvailableUpdate>("update-available", (e) => cb(e.payload)).catch(() => () => {});
}

/** Download, check the signature, install and restart. Resolves only on failure. */
export async function installUpdate(onProgress?: (progress: UpdateProgress) => void): Promise<void> {
  const t = tauri();
  if (!t) throw new Error("updates are installed by the desktop app");
  // Progress is an extra: an install goes ahead without it.
  const stop = onProgress
    ? await t.event?.listen<UpdateProgress>("update-progress", (e) => onProgress(e.payload)).catch(() => undefined)
    : undefined;
  try {
    await t.core.invoke("install_update");
  } finally {
    stop?.();
  }
}

export interface TalkShortcut {
  supported: boolean;
  enabled: boolean;
  /** Such as "Super + J". */
  keys: string;
}

/** The desktop-wide key that opens Talk. Null in a browser and in an older app. */
export async function talkShortcut(): Promise<TalkShortcut | null> {
  const t = tauri();
  if (!t) return null;
  const now = await t.core.invoke<TalkShortcut | null>("get_talk_shortcut").catch(() => null);
  return now?.supported ? now : null;
}

export async function setTalkShortcut(enabled: boolean): Promise<TalkShortcut> {
  const t = tauri();
  if (!t) throw new Error("only in the desktop app");
  return t.core.invoke<TalkShortcut>("set_talk_shortcut", { enabled });
}

interface TauriWindow {
  label?: string;
  minimize: () => Promise<void>;
  unminimize?: () => Promise<void>;
  show?: () => Promise<void>;
  setFocus?: () => Promise<void>;
  toggleMaximize: () => Promise<void>;
  close: () => Promise<void>;
  isMaximized: () => Promise<boolean>;
  startDragging?: () => Promise<void>;
  onResized: (cb: () => void) => Promise<() => void>;
}

function currentWindow(): TauriWindow | null {
  const w = (window as unknown as { __TAURI__?: { window?: { getCurrentWindow: () => TauriWindow } } }).__TAURI__?.window;
  return w ? w.getCurrentWindow() : null;
}

export function isOrbWindow(): boolean {
  return currentWindow()?.label === "orb";
}

export const isMac = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);

/** The desktop window draws its own title bar; on macOS the system keeps its traffic lights. */
export function ownTitleBar(): boolean {
  return isDesktop() && !isMac;
}

export const windowControls = {
  minimize: () => void currentWindow()?.minimize(),
  minimizeAsync: () => currentWindow()?.minimize() ?? Promise.resolve(),
  restore: async () => {
    const t = tauri();
    if (!t) return;
    try {
      await t.core.invoke("restore_main_window");
      return;
    } catch {
      // Older desktop shells lack `restore_main_window`; fall back to window API or `open_main_route`.
    }
    const w = currentWindow();
    if (w) {
      try {
        await w.unminimize?.();
        await w.show?.();
        await w.setFocus?.();
        return;
      } catch {
        // `core:window:allow-unminimize` may be absent on older builds.
      }
    }
    const curRoute = `${window.location.pathname}${window.location.search}`;
    await t.core.invoke("open_main_route", { route: curRoute }).catch(() => {});
  },
  toggleMaximize: () => void currentWindow()?.toggleMaximize(),
  close: () => void currentWindow()?.close(),
  drag: () => void currentWindow()?.startDragging?.(),
  isMaximized: async () => (await currentWindow()?.isMaximized()) ?? false,
  onResized: (cb: () => void) => currentWindow()?.onResized(cb) ?? Promise.resolve(() => {}),
};

/** ⌘ on a Mac, Ctrl elsewhere, for labels. */
export const MOD = isMac ? "⌘" : "Ctrl";

export async function toggleOrbWindow(): Promise<boolean | null> {
  const t = tauri();
  if (!t) return null;
  return t.core.invoke<boolean>("toggle_orb_window");
}

export async function openMainRoute(route: string): Promise<void> {
  const t = tauri();
  if (!t) {
    window.location.href = route;
    return;
  }
  await t.core.invoke("open_main_route", { route });
}

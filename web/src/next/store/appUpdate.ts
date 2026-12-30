import { useCallback, useRef, useSyncExternalStore } from "react";
import { api, type WebUpdateCheck } from "../../api";
import {
  checkForUpdate,
  getAutoUpdate,
  getPendingUpdate,
  installUpdate,
  isDesktop,
  onUpdateAvailable,
  setAutoUpdate as desktopSetAutoUpdate,
  type AvailableUpdate,
  type UpdateProgress,
} from "../../desktop";
import {
  AUTO_UPDATE_INITIAL_DELAY_MS,
  AUTO_UPDATE_INTERVAL_MS,
  AUTO_UPDATE_STORAGE_KEY,
  DISMISSED_VERSION_KEY,
  formatUpdateReason,
  isValidWebUpdatePayload,
  parseAutoUpdatePref,
} from "./appUpdateLogic";

export type AppUpdateStatus =
  | "idle"
  | "checking"
  | "latest"
  | "available"
  | "installing"
  | "done"
  | "check-failed"
  | "install-failed";

export interface AppUpdateSnapshot {
  status: AppUpdateStatus;
  autoUpdate: boolean;
  desktopUpdate: AvailableUpdate | null;
  webUpdate: WebUpdateCheck | null;
  progress: UpdateProgress | null;
  note: string | null;
  error: string | null;
  dismissedVersion: string | null;
  doneDismissed: boolean;
  installSource: "rail" | "settings" | null;
}

function readStorage(key: string): string | null {
  try {
    return typeof localStorage !== "undefined" ? localStorage.getItem(key) : null;
  } catch {
    return null;
  }
}

function writeStorage(key: string, value: string): void {
  try {
    if (typeof localStorage !== "undefined") localStorage.setItem(key, value);
  } catch {
    // Ignore storage errors (private mode / quota).
  }
}

function removeStorage(key: string): void {
  try {
    if (typeof localStorage !== "undefined") localStorage.removeItem(key);
  } catch {
    // Ignore storage errors.
  }
}

export function selectAvailableVersion(s: AppUpdateSnapshot): string | null {
  if (s.desktopUpdate?.version) return s.desktopUpdate.version;
  if (s.webUpdate?.update_available && s.webUpdate.latest_version) return s.webUpdate.latest_version;
  return null;
}

export function selectCanInstallUpdate(s: AppUpdateSnapshot, desktop: boolean): boolean {
  if (desktop) return Boolean(s.desktopUpdate);
  return Boolean(s.webUpdate?.update_available && s.webUpdate.asset_url);
}

class AppUpdateStore {
  private state: AppUpdateSnapshot = {
    status: "idle",
    autoUpdate: parseAutoUpdatePref(readStorage(AUTO_UPDATE_STORAGE_KEY)),
    desktopUpdate: null,
    webUpdate: null,
    progress: null,
    note: null,
    error: null,
    dismissedVersion: readStorage(DISMISSED_VERSION_KEY),
    doneDismissed: false,
    installSource: null,
  };

  private listeners = new Set<() => void>();
  private refCount = 0;
  private autoTimer: number | null = null;
  private lastAutoCheckAt = 0;
  private desktopHasNativeAuto = false;
  private unlistenDesktop: (() => void) | null = null;
  private onStorageBound: ((e: StorageEvent) => void) | null = null;
  private onVisibilityBound: (() => void) | null = null;

  subscribe = (cb: () => void): (() => void) => {
    this.listeners.add(cb);
    return () => {
      this.listeners.delete(cb);
    };
  };

  getSnapshot = (): AppUpdateSnapshot => this.state;

  private setState(patch: Partial<AppUpdateSnapshot>): void {
    const next = { ...this.state, ...patch };
    let changed = false;
    for (const k of Object.keys(patch) as (keyof AppUpdateSnapshot)[]) {
      if (!Object.is(this.state[k], next[k])) {
        changed = true;
        break;
      }
    }
    if (!changed) return;
    this.state = next;
    for (const cb of this.listeners) cb();
  }

  private clearTimer(): void {
    if (this.autoTimer !== null && typeof window !== "undefined") {
      window.clearTimeout(this.autoTimer);
    }
    this.autoTimer = null;
  }

  private scheduleAutoCheck(delayMs: number): void {
    this.clearTimer();
    if (this.refCount <= 0 || !this.state.autoUpdate || typeof window === "undefined") return;
    this.autoTimer = window.setTimeout(() => {
      this.autoTimer = null;
      void this.runQuietAutoCheck();
    }, delayMs);
  }

  private async runQuietAutoCheck(): Promise<void> {
    if (this.refCount <= 0 || !this.state.autoUpdate) return;
    if (typeof document !== "undefined" && document.hidden) {
      this.scheduleAutoCheck(AUTO_UPDATE_INTERVAL_MS);
      return;
    }
    const { status } = this.state;
    if (status === "checking" || status === "installing" || status === "done") {
      this.scheduleAutoCheck(AUTO_UPDATE_INTERVAL_MS);
      return;
    }

    const desktop = isDesktop();
    try {
      if (desktop) {
        const found = await checkForUpdate();
        if (this.refCount <= 0) return;
        this.lastAutoCheckAt = Date.now();
        if (found) {
          if (this.state.status !== "installing") {
            this.setState({ desktopUpdate: found, status: "available", error: null, note: null });
          }
        } else if (this.state.status === "idle") {
          this.setState({ desktopUpdate: null, status: "latest" });
        }
      } else {
        const found = await api.checkUpdate({ auto: true });
        if (this.refCount <= 0) return;
        if (isValidWebUpdatePayload(found)) {
          this.lastAutoCheckAt = Date.now();
          if (found.update_available) {
            if (this.state.status !== "installing") {
              this.setState({ webUpdate: found, status: "available", error: null, note: null });
            }
          } else if (this.state.status === "idle") {
            this.setState({ webUpdate: found, status: "latest" });
          }
        }
      }
    } catch {
      // Quiet background checks never surface errors.
    } finally {
      if (this.refCount > 0 && this.state.autoUpdate && (!desktop || !this.desktopHasNativeAuto)) {
        this.scheduleAutoCheck(AUTO_UPDATE_INTERVAL_MS);
      }
    }
  }

  start(): void {
    this.refCount += 1;
    if (this.refCount > 1) return;

    this.setState({
      autoUpdate: parseAutoUpdatePref(readStorage(AUTO_UPDATE_STORAGE_KEY)),
      dismissedVersion: readStorage(DISMISSED_VERSION_KEY),
    });

    if (typeof window !== "undefined") {
      this.onStorageBound = (e: StorageEvent) => {
        if (e.key === AUTO_UPDATE_STORAGE_KEY) {
          const nextAuto = parseAutoUpdatePref(e.newValue);
          this.setState({ autoUpdate: nextAuto });
          if (!isDesktop() || !this.desktopHasNativeAuto) {
            if (nextAuto) {
              this.scheduleAutoCheck(this.lastAutoCheckAt === 0 ? AUTO_UPDATE_INITIAL_DELAY_MS : AUTO_UPDATE_INTERVAL_MS);
            } else {
              this.clearTimer();
            }
          }
        } else if (e.key === DISMISSED_VERSION_KEY) {
          this.setState({ dismissedVersion: e.newValue || null });
        }
      };
      window.addEventListener("storage", this.onStorageBound);
    }

    if (isDesktop()) {
      void getPendingUpdate().then((info) => {
        if (this.refCount <= 0 || !info) return;
        if (this.state.status !== "installing") {
          this.setState({ desktopUpdate: info, status: "available", error: null, note: null });
        }
      });

      void onUpdateAvailable((info) => {
        if (this.refCount <= 0) return;
        if (this.state.status !== "installing") {
          this.setState({ desktopUpdate: info, status: "available", error: null, note: null });
        }
      }).then((unlisten) => {
        if (this.refCount <= 0) {
          unlisten();
        } else {
          this.unlistenDesktop = unlisten;
        }
      });

      void getAutoUpdate().then((val) => {
        if (this.refCount <= 0) return;
        if (typeof val === "boolean") {
          this.desktopHasNativeAuto = true;
          writeStorage(AUTO_UPDATE_STORAGE_KEY, val ? "1" : "0");
          this.setState({ autoUpdate: val });
        } else {
          this.desktopHasNativeAuto = false;
          if (this.state.autoUpdate) {
            this.scheduleAutoCheck(AUTO_UPDATE_INITIAL_DELAY_MS);
          }
        }
      });
    } else {
      if (this.state.autoUpdate) {
        this.scheduleAutoCheck(AUTO_UPDATE_INITIAL_DELAY_MS);
      }

      if (typeof document !== "undefined") {
        this.onVisibilityBound = () => {
          if (
            !document.hidden &&
            this.state.autoUpdate &&
            this.lastAutoCheckAt > 0 &&
            Date.now() - this.lastAutoCheckAt >= AUTO_UPDATE_INTERVAL_MS
          ) {
            this.scheduleAutoCheck(3_000);
          }
        };
        document.addEventListener("visibilitychange", this.onVisibilityBound);
      }
    }
  }

  stop(): void {
    this.refCount = Math.max(0, this.refCount - 1);
    if (this.refCount > 0) return;

    this.clearTimer();

    if (this.onStorageBound && typeof window !== "undefined") {
      window.removeEventListener("storage", this.onStorageBound);
      this.onStorageBound = null;
    }

    if (this.onVisibilityBound && typeof document !== "undefined") {
      document.removeEventListener("visibilitychange", this.onVisibilityBound);
      this.onVisibilityBound = null;
    }

    if (this.unlistenDesktop) {
      const fn = this.unlistenDesktop;
      this.unlistenDesktop = null;
      fn();
    }
  }

  async checkNow(): Promise<void> {
    this.setState({ status: "checking", error: null, note: null });
    try {
      if (isDesktop()) {
        const found = await checkForUpdate();
        if (found) {
          const clearDismissed = found.version === this.state.dismissedVersion;
          if (clearDismissed) removeStorage(DISMISSED_VERSION_KEY);
          this.setState({
            desktopUpdate: found,
            status: "available",
            ...(clearDismissed ? { dismissedVersion: null } : {}),
          });
        } else {
          this.setState({ desktopUpdate: null, status: "latest" });
        }
      } else {
        const found = await api.checkUpdate();
        if (found.update_available) {
          const clearDismissed = found.latest_version === this.state.dismissedVersion;
          if (clearDismissed) removeStorage(DISMISSED_VERSION_KEY);
          this.setState({
            webUpdate: found,
            status: "available",
            ...(clearDismissed ? { dismissedVersion: null } : {}),
          });
        } else {
          this.setState({ webUpdate: found, status: "latest" });
        }
      }
    } catch (err) {
      this.setState({
        error: `Couldn’t check for updates.${formatUpdateReason(err)}`,
        status: "check-failed",
      });
    }
  }

  async installNow(source: "rail" | "settings" = "settings"): Promise<void> {
    if (this.state.status === "installing") return;
    this.setState({
      status: "installing",
      error: null,
      progress: null,
      doneDismissed: false,
      installSource: source,
    });

    if (isDesktop()) {
      try {
        await installUpdate((p) => {
          this.setState({ progress: p });
        });
        this.setState({ status: "done" });
      } catch (err) {
        this.setState({
          error: `Couldn’t install the update.${formatUpdateReason(err)}`,
          status: "install-failed",
          progress: null,
        });
      }
      return;
    }

    // Browser mode: poll daemon download progress one request at a time, twice a second,
    // stopping immediately when applyUpdate settles.
    let stopped = false;
    let pollTimer: number | null = null;
    const stopPolling = () => {
      stopped = true;
      if (pollTimer !== null && typeof window !== "undefined") {
        window.clearTimeout(pollTimer);
      }
      pollTimer = null;
    };

    const poll = async () => {
      const now = await api.updateProgress().catch(() => null);
      if (stopped) return;
      if (now) this.setState({ progress: now });
      if (typeof window !== "undefined") {
        pollTimer = window.setTimeout(() => void poll(), 500);
      }
    };
    void poll();

    try {
      const res = await api.applyUpdate();
      stopPolling();
      removeStorage(DISMISSED_VERSION_KEY);
      this.setState({
        note: `Updated to ${res.updated_to}. Restart Taskmaster to finish applying.`,
        status: "done",
        progress: null,
        dismissedVersion: null,
      });
    } catch (err) {
      stopPolling();
      this.setState({
        error: `Couldn’t install the update.${formatUpdateReason(err)}`,
        status: "install-failed",
        progress: null,
      });
    } finally {
      stopPolling();
    }
  }

  async setAutoUpdate(enabled: boolean): Promise<void> {
    writeStorage(AUTO_UPDATE_STORAGE_KEY, enabled ? "1" : "0");
    this.setState({ autoUpdate: enabled });

    if (isDesktop()) {
      await desktopSetAutoUpdate(enabled);
      if (!this.desktopHasNativeAuto) {
        if (enabled) {
          this.scheduleAutoCheck(this.lastAutoCheckAt === 0 ? AUTO_UPDATE_INITIAL_DELAY_MS : AUTO_UPDATE_INTERVAL_MS);
        } else {
          this.clearTimer();
        }
      }
    } else if (enabled) {
      this.scheduleAutoCheck(this.lastAutoCheckAt === 0 ? AUTO_UPDATE_INITIAL_DELAY_MS : AUTO_UPDATE_INTERVAL_MS);
    } else {
      this.clearTimer();
    }
  }

  dismiss(): void {
    if (this.state.status === "done" || this.state.status === "install-failed") {
      this.setState({ doneDismissed: true });
      return;
    }
    const version = selectAvailableVersion(this.state);
    if (version) {
      writeStorage(DISMISSED_VERSION_KEY, version);
      this.setState({ dismissedVersion: version });
    }
  }
}

export const appUpdate = new AppUpdateStore();

export function useAppUpdate<T>(selector: (state: AppUpdateSnapshot) => T): T {
  const selectorRef = useRef(selector);
  selectorRef.current = selector;
  const getSnapshot = useCallback(() => selectorRef.current(appUpdate.getSnapshot()), []);
  return useSyncExternalStore(appUpdate.subscribe, getSnapshot);
}

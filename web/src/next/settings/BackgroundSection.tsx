import { useCallback, useEffect, useState } from "react";
import { Power, RefreshCw } from "lucide-react";
import { isDesktop } from "../../desktop";
import {
  InlineConfirm,
  SectionError,
  SettingSubsection,
  SettingSwitch,
} from "./sectionShared";

interface BackgroundState {
  keep_working_on_close: boolean;
  start_on_login: boolean;
  autostart_supported: boolean;
  daemon_status: "running" | "restarting" | "stopped" | string;
  daemon_detail: string;
  daemon_attached: boolean;
}

interface TauriCore {
  invoke: <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
}

function invokeDesktop<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const core = (window as unknown as { __TAURI__?: { core?: TauriCore } }).__TAURI__?.core;
  if (!core) {
    return Promise.reject(new Error("Desktop commands are unavailable."));
  }
  return core.invoke<T>(command, args);
}

function statusLabel(status: string): string {
  if (status === "running") return "Running";
  if (status === "restarting") return "Restarting";
  return "Stopped";
}

export function BackgroundSection() {
  const desktop = isDesktop();
  const [state, setState] = useState<BackgroundState | null>(null);
  const [unsupported, setUnsupported] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [confirmQuit, setConfirmQuit] = useState(false);

  const load = useCallback(async () => {
    if (!desktop) return;
    try {
      const next = await invokeDesktop<BackgroundState>("get_background_state");
      setState(next);
      setError(null);
      setUnsupported(false);
    } catch {
      // Older shells or web e2e stubs without background commands stay quiet.
      setUnsupported(true);
    }
  }, [desktop]);

  useEffect(() => {
    void load();
  }, [load]);

  if (!desktop || unsupported || !state) {
    return null;
  }

  const toggleKeepWorking = async (next: boolean) => {
    const prev = state;
    setState({ ...state, keep_working_on_close: next });
    setBusy("keep_working");
    setError(null);
    try {
      const updated = await invokeDesktop<BackgroundState>("set_keep_working_on_close", {
        enabled: next,
      });
      setState(updated);
    } catch {
      setState(prev);
      setError("Couldn’t save background behavior. Try again.");
    } finally {
      setBusy(null);
    }
  };

  const toggleStartOnLogin = async (next: boolean) => {
    const prev = state;
    setState({ ...state, start_on_login: next });
    setBusy("start_on_login");
    setError(null);
    try {
      const updated = await invokeDesktop<BackgroundState>("set_start_on_login", {
        enabled: next,
      });
      setState(updated);
    } catch {
      setState(prev);
      setError("Couldn’t update login startup entry. Try again.");
    } finally {
      setBusy(null);
    }
  };

  const restartService = async () => {
    setBusy("restart");
    setError(null);
    try {
      const updated = await invokeDesktop<BackgroundState>("restart_daemon");
      setState(updated);
    } catch {
      setError("Couldn’t restart the background service. Try again.");
      void load();
    } finally {
      setBusy(null);
    }
  };

  const quitApp = async () => {
    setBusy("quit");
    setError(null);
    try {
      await invokeDesktop<void>("quit_app");
    } catch {
      setError("Couldn’t quit Taskmaster.");
      setBusy(null);
      setConfirmQuit(false);
    }
  };

  const isRunning = state.daemon_status === "running";
  const isStopped = state.daemon_status === "stopped";

  return (
    <SettingSubsection
      title="Background"
      description="Control how Taskmaster runs on this computer when the window is closed."
      testId="settings-background"
    >
      {error && <SectionError message={error} onRetry={() => void load()} />}

      <div className="tm-setting-group">
        <div className="tm-setting-row">
          <div className="tm-setting-copy">
            <div className="tm-setting-label">
              <span>Background service</span>
              <span
                className={`tm-setting-status ${isRunning ? "is-ok" : "is-warn"}`}
                data-testid="background-daemon-status"
              >
                · {statusLabel(state.daemon_status)}
              </span>
            </div>
            <p className="tm-setting-desc" data-testid="background-daemon-detail">
              {state.daemon_detail}
            </p>
          </div>
          {isStopped && (
            <div className="tm-setting-actions">
              <button
                type="button"
                className="tm-btn-subtle"
                disabled={busy !== null}
                onClick={() => void restartService()}
                data-testid="background-restart-btn"
              >
                <RefreshCw size={14} strokeWidth={1.7} aria-hidden />
                <span>{busy === "restart" ? "Starting…" : "Start again"}</span>
              </button>
            </div>
          )}
        </div>

        <div className="tm-setting-row is-switch-row">
          <div className="tm-setting-copy">
            <div className="tm-setting-label">Keep working when the window is closed</div>
            <p className="tm-setting-desc">
              Closing the window hides Taskmaster so reminders, routines, and jobs keep running. Open it again from its app icon.
            </p>
          </div>
          <SettingSwitch
            checked={state.keep_working_on_close}
            disabled={busy !== null}
            label="Keep working when the window is closed"
            onChange={(next) => void toggleKeepWorking(next)}
            testId="background-keep-working-switch"
          />
        </div>

        {state.autostart_supported && (
          <div className="tm-setting-row is-switch-row">
            <div className="tm-setting-copy">
              <div className="tm-setting-label">Start when I log in</div>
              <p className="tm-setting-desc">
                Launch Taskmaster hidden in the background when you sign in to this computer.
              </p>
            </div>
            <SettingSwitch
              checked={state.start_on_login}
              disabled={busy !== null}
              label="Start when I log in"
              onChange={(next) => void toggleStartOnLogin(next)}
              testId="background-autostart-switch"
            />
          </div>
        )}

        <div className="tm-setting-row-block">
          <div className="tm-setting-row-top">
            <div className="tm-setting-copy">
              <div className="tm-setting-label">Quit Taskmaster</div>
              <p className="tm-setting-desc">
                {state.daemon_attached
                  ? "Close this desktop window. The externally started service will keep running."
                  : "Stop the background service and close Taskmaster completely."}
              </p>
            </div>
            {!confirmQuit && (
              <div className="tm-setting-actions">
                <button
                  type="button"
                  className="tm-btn-subtle"
                  disabled={busy !== null}
                  onClick={() => setConfirmQuit(true)}
                  data-testid="background-quit-btn"
                >
                  <Power size={14} strokeWidth={1.7} aria-hidden />
                  <span>Quit Taskmaster</span>
                </button>
              </div>
            )}
          </div>
          {confirmQuit && (
            <InlineConfirm
              prompt={
                state.daemon_attached
                  ? "Close Taskmaster now?"
                  : "Stop the background service and quit Taskmaster?"
              }
              confirmLabel="Quit now"
              busy={busy === "quit"}
              onConfirm={() => void quitApp()}
              onCancel={() => setConfirmQuit(false)}
              testId="background-quit-confirm"
            />
          )}
        </div>
      </div>
    </SettingSubsection>
  );
}

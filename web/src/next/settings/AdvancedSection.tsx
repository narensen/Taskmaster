import { useCallback, useEffect, useRef, useState, lazy, Suspense } from "react";
import { RefreshCw } from "lucide-react";
import {
  api,
  type ApprovalMode,
  type DaemonSettings,
  type DoctorReport,
} from "../../api";
import {
  appVersion,
  checkForUpdate,
  installUpdate,
  isDesktop,
  type AvailableUpdate,
  type UpdateProgress,
} from "../../desktop";
import { APPROVAL_MODES } from "../../format";
import { store } from "../store/clientStore";
import { BackgroundSection } from "./BackgroundSection";
import { ScreenSection } from "./ScreenSection";
import {
  SectionEmpty,
  SectionError,
  SectionLoading,
  SettingSubsection,
  SettingSwitch,
} from "./sectionShared";
import { filesAreHere } from "../ui/filesHere";
import { sizeText } from "../ui/files";

const FilePicker = lazy(() => import("../ui/FilePicker").then((m) => ({ default: m.FilePicker })));

interface DrawingModeInfo {
  mode: "gpu" | "cpu" | string;
  is_slow: boolean;
  crashes_in_window: number;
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

const APPROVAL_COPY: Record<ApprovalMode, string> = {
  always: "Always ask",
  risky: "Risky actions",
  never: "Off",
};

function expiryText(secs: number): string {
  if (secs < 60 || secs % 60 !== 0) return secs === 1 ? "1 second" : `${secs} seconds`;
  return secs === 60 ? "1 minute" : `${secs / 60} minutes`;
}

/** The reason behind a failure. The desktop app rejects with a plain string, the daemon with an Error. */
function reason(err: unknown): string {
  const text = (err instanceof Error ? err.message : typeof err === "string" ? err : "").trim();
  return text ? ` ${text.charAt(0).toUpperCase()}${text.slice(1)}${/[.!?]$/.test(text) ? "" : "."}` : "";
}

function installText(progress: UpdateProgress | null): string {
  if (!progress?.downloaded) return "Starting the download…";
  const { downloaded, total } = progress;
  if (!total) return `Downloading: ${sizeText(downloaded)} so far.`;
  if (downloaded >= total) return "Downloaded. Checking and installing…";
  return `Downloading: ${sizeText(downloaded)} of ${sizeText(total)} (${Math.floor((downloaded / total) * 100)}%).`;
}

export function AdvancedSection() {
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [settings, setSettings] = useState<DaemonSettings | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saving, setSaving] = useState<string | null>(null);

  // Export / Import
  const importInputRef = useRef<HTMLInputElement>(null);
  const [transferBusy, setTransferBusy] = useState<"export" | "import" | null>(null);
  const [transferError, setTransferError] = useState<string | null>(null);
  const [transferNote, setTransferNote] = useState<string | null>(null);

  // Logs & diagnostics (loaded on demand)
  const [logsOpen, setLogsOpen] = useState(false);
  const [logsLoading, setLogsLoading] = useState(false);
  const [logsError, setLogsError] = useState<string | null>(null);
  const [logsData, setLogsData] = useState<{ path: string | null; lines: string[] } | null>(null);

  const [doctorLoading, setDoctorLoading] = useState(false);
  const [doctorError, setDoctorError] = useState<string | null>(null);
  const [doctorReport, setDoctorReport] = useState<DoctorReport | null>(null);

  // Updates & desktop drawing mode
  const desktop = isDesktop();
  const [desktopVer, setDesktopVer] = useState<string | null>(null);
  const [drawingMode, setDrawingMode] = useState<DrawingModeInfo | null>(null);
  const [restartingWindow, setRestartingWindow] = useState(false);
  const [updateState, setUpdateState] = useState<
    "idle" | "checking" | "latest" | "available" | "installing" | "done" | "check-failed" | "install-failed"
  >("idle");
  const [desktopUpdate, setDesktopUpdate] = useState<AvailableUpdate | null>(null);
  const [webUpdate, setWebUpdate] = useState<Awaited<ReturnType<typeof api.checkUpdate>> | null>(null);
  const [updateProgress, setUpdateProgress] = useState<UpdateProgress | null>(null);
  const [updateNote, setUpdateNote] = useState<string | null>(null);
  const [updateError, setUpdateError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      // One request per open section (logs, diagnostics, and update checks run on demand).
      const data = await api.settings();
      setSettings(data);
    } catch {
      setError("Couldn’t load advanced settings.");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
    if (desktop) {
      void appVersion().then(setDesktopVer).catch(() => undefined);
      void invokeDesktop<DrawingModeInfo>("get_drawing_mode")
        .then((info) => {
          if (info && typeof info.mode === "string") setDrawingMode(info);
        })
        .catch(() => undefined);
    }
  }, [load, desktop]);

  const restartWindow = async () => {
    setRestartingWindow(true);
    try {
      await invokeDesktop<void>("restart_webview");
    } catch {
      store.pushNotice("Couldn’t restart the window. Try again.", "error");
      setRestartingWindow(false);
    }
  };

  const updateApprovalMode = async (mode: ApprovalMode) => {
    if (!settings) return;
    const prev = settings;
    setSettings({
      ...settings,
      approvals: {
        mode,
        timeout_secs: settings.approvals?.timeout_secs ?? 300,
        master_answers: settings.approvals?.master_answers,
      },
    });
    setSaving("approvals");
    setSaveError(null);
    try {
      const updated = await api.setApprovals({ approvals: mode });
      setSettings(updated);
      store.pushNotice(`Approvals set to ${APPROVAL_COPY[mode].toLowerCase()}.`);
    } catch {
      setSettings(prev);
      setSaveError("Couldn’t update approval settings. Try again.");
    } finally {
      setSaving(null);
    }
  };

  const updateSandbox = async (patch: { shell?: boolean; package_indexes?: boolean }) => {
    if (!settings) return;
    const prev = settings;
    setSettings({
      ...settings,
      sandbox: {
        shell: patch.shell ?? settings.sandbox?.shell ?? true,
        package_indexes: patch.package_indexes ?? settings.sandbox?.package_indexes ?? true,
        available: settings.sandbox?.available ?? true,
      },
    });
    setSaving("sandbox");
    setSaveError(null);
    try {
      const updated = await api.setSandbox(patch);
      setSettings(updated);
    } catch {
      setSettings(prev);
      setSaveError("Couldn’t update sandbox settings. Try again.");
    } finally {
      setSaving(null);
    }
  };

  const exportSettings = async () => {
    setTransferBusy("export");
    setTransferError(null);
    setTransferNote(null);
    try {
      const res = await api.exportSettings();
      const blob = new Blob([`${JSON.stringify(res.settings, null, 2)}\n`], {
        type: "application/json",
      });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = "taskmaster-settings.json";
      a.click();
      URL.revokeObjectURL(url);
      setTransferNote("Settings exported. Tokens and passwords were left out.");
      store.pushNotice("Settings exported.");
    } catch {
      setTransferError("Couldn’t export your settings. Try again.");
    } finally {
      setTransferBusy(null);
    }
  };

  const [picking, setPicking] = useState(false);
  const importSettings = async (read: () => Promise<unknown>) => {
    setTransferBusy("import");
    setTransferError(null);
    setTransferNote(null);
    try {
      const parsed = await read();
      const body =
        parsed && typeof parsed === "object" && "settings" in parsed
          ? (parsed as { settings: unknown }).settings
          : parsed;
      const updated = await api.importSettings(body);
      setSettings(updated);
      setTransferNote("Settings imported.");
      store.pushNotice("Settings imported.");
    } catch {
      setTransferError("Couldn’t import that file. Choose a valid Taskmaster settings file.");
    } finally {
      setTransferBusy(null);
    }
  };

  const fetchLogs = async () => {
    setLogsLoading(true);
    setLogsError(null);
    try {
      const res = await api.logs();
      setLogsData(res);
    } catch {
      setLogsError("Couldn’t read recent logs.");
    } finally {
      setLogsLoading(false);
    }
  };

  const toggleLogs = () => {
    const next = !logsOpen;
    setLogsOpen(next);
    if (next && !logsData && !logsLoading) {
      void fetchLogs();
    }
  };

  const runDiagnostics = async () => {
    setDoctorLoading(true);
    setDoctorError(null);
    try {
      const report = await api.doctor();
      setDoctorReport(report);
    } catch {
      setDoctorError("Couldn’t run diagnostics right now.");
    } finally {
      setDoctorLoading(false);
    }
  };

  const runUpdateCheck = async () => {
    setUpdateState("checking");
    setUpdateError(null);
    setUpdateNote(null);
    try {
      if (desktop) {
        const found = await checkForUpdate();
        setDesktopUpdate(found);
        setUpdateState(found ? "available" : "latest");
      } else {
        const found = await api.checkUpdate();
        setWebUpdate(found);
        setUpdateState(found.update_available ? "available" : "latest");
      }
    } catch (err) {
      setUpdateError(`Couldn’t check for updates.${reason(err)}`);
      setUpdateState("check-failed");
    }
  };

  const applyUpdate = async () => {
    setUpdateState("installing");
    setUpdateError(null);
    setUpdateProgress(null);
    try {
      if (desktop) {
        await installUpdate(setUpdateProgress);
        setUpdateState("done");
      } else {
        const res = await api.applyUpdate();
        setUpdateNote(`Updated to ${res.updated_to}. Restart Taskmaster to finish applying.`);
        setUpdateState("done");
      }
    } catch (err) {
      setUpdateError(`Couldn’t install the update.${reason(err)}`);
      setUpdateState("install-failed");
    }
  };

  // The daemon downloads by itself in the browser version, so ask it how far it is: one small
  // request at a time, twice a second, and only while an install runs.
  useEffect(() => {
    if (desktop || updateState !== "installing") return;
    let stopped = false;
    let timer = 0;
    const poll = async () => {
      const now = await api.updateProgress().catch(() => null);
      if (stopped) return;
      if (now) setUpdateProgress(now);
      timer = window.setTimeout(() => void poll(), 500);
    };
    void poll();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, [desktop, updateState]);

  const currentVersion = desktopVer || webUpdate?.current_version || settings?.version || null;

  return (
    <div className="tm-settings-section-body" data-testid="settings-advanced">
      <BackgroundSection />
      <ScreenSection />
      {drawingMode && (
        <div className="tm-setting-group" data-testid="advanced-drawing-section">
          <div className="tm-setting-row">
            <div className="tm-setting-copy">
              <p className="tm-setting-desc" data-testid="advanced-drawing-mode">
                {drawingMode.is_slow
                  ? "Drawing: Processor (slower mode after repeated web view crashes)."
                  : "Drawing: Graphics card."}
              </p>
            </div>
            {drawingMode.is_slow && (
              <div className="tm-setting-actions">
                <button
                  type="button"
                  className="tm-btn-subtle"
                  disabled={restartingWindow}
                  onClick={() => void restartWindow()}
                  data-testid="advanced-restart-window-btn"
                >
                  <RefreshCw size={14} strokeWidth={1.7} aria-hidden />
                  <span>{restartingWindow ? "Restarting…" : "Restart the window"}</span>
                </button>
              </div>
            )}
          </div>
        </div>
      )}
      {loading ? (
        <SectionLoading label="Loading advanced settings…" />
      ) : error && !settings ? (
        <SectionError message={error} onRetry={() => void load()} />
      ) : (
        <>
          {saveError && <SectionError message={saveError} />}

          {settings && !settings.approvals && !settings.sandbox && (
            <SectionEmpty
              title="No approval or sandbox controls reported."
              detail="Export, logs, and updates are still available below."
            />
          )}

          {settings?.approvals && (
            <SettingSubsection
              title="Approvals"
              description={`Choose when actions need your yes. Unanswered requests expire after ${expiryText(settings.approvals.timeout_secs)}.`}
            >
              <div className="tm-setting-group">
                <div className="tm-setting-row">
                  <div className="tm-setting-copy">
                    <div className="tm-setting-label">Approval rule</div>
                    <p className="tm-setting-desc">Automatic safety checks stay on in every mode.</p>
                  </div>
                  <div
                    className="tm-segmented"
                    role="radiogroup"
                    aria-label="Approval rule"
                    data-testid="advanced-approvals"
                  >
                    {APPROVAL_MODES.map((mode) => (
                      <button
                        key={mode}
                        type="button"
                        role="radio"
                        aria-checked={settings.approvals?.mode === mode}
                        disabled={saving !== null}
                        className={`tm-seg-btn ${settings.approvals?.mode === mode ? "is-on" : ""}`}
                        onClick={() => void updateApprovalMode(mode)}
                      >
                        {APPROVAL_COPY[mode]}
                      </button>
                    ))}
                  </div>
                </div>
              </div>
            </SettingSubsection>
          )}

          {settings?.sandbox && (
            <SettingSubsection
              title="Sandbox"
              description="Limit what background tasks can run or download on this computer."
            >
              {!settings.sandbox.available && (
                <p className="tm-setting-desc">
                  Sandboxing isn’t available on this computer, so commands stay disabled.
                </p>
              )}
              <div className="tm-setting-group">
                <div className="tm-setting-row is-switch-row">
                  <div className="tm-setting-copy">
                    <div className="tm-setting-label">Allow commands inside sandbox</div>
                    <p className="tm-setting-desc">Let tasks run tests and checks inside an isolated sandbox.</p>
                  </div>
                  <SettingSwitch
                    checked={settings.sandbox.shell}
                    disabled={saving !== null}
                    label="Allow commands inside sandbox"
                    onChange={(next) => void updateSandbox({ shell: next })}
                    testId="advanced-sandbox-shell"
                  />
                </div>
                <div className="tm-setting-row is-switch-row">
                  <div className="tm-setting-copy">
                    <div className="tm-setting-label">Allow package downloads</div>
                    <p className="tm-setting-desc">Permit downloads from standard package registries only.</p>
                  </div>
                  <SettingSwitch
                    checked={settings.sandbox.package_indexes}
                    disabled={saving !== null}
                    label="Allow package downloads"
                    onChange={(next) => void updateSandbox({ package_indexes: next })}
                    testId="advanced-sandbox-packages"
                  />
                </div>
              </div>
            </SettingSubsection>
          )}

          <SettingSubsection
            title="Export and import"
            description="Back up or restore your settings file. Tokens and passwords are never included."
          >
            <div className="tm-setting-actions">
              <button
                type="button"
                className="tm-btn-subtle"
                disabled={transferBusy !== null}
                onClick={() => void exportSettings()}
                data-testid="advanced-export-btn"
              >
                {transferBusy === "export" ? "Exporting…" : "Export settings"}
              </button>
              <button
                type="button"
                className="tm-btn-subtle"
                disabled={transferBusy !== null}
                onClick={() => (filesAreHere() ? setPicking(true) : importInputRef.current?.click())}
                data-testid="advanced-import-btn"
              >
                {transferBusy === "import" ? "Importing…" : "Import settings"}
              </button>
              <input
                ref={importInputRef}
                type="file"
                accept="application/json,.json"
                className="sr-only"
                aria-label="Choose settings file to import"
                onChange={(e) => {
                  const file = e.target.files?.[0];
                  if (file) void importSettings(async () => JSON.parse(await file.text()) as unknown);
                  e.target.value = "";
                }}
              />
            </div>
            {picking && (
              <Suspense fallback={null}>
                <FilePicker
                  title="Import settings"
                  action="Import"
                  accept={["json"]}
                  onPick={([file]) => {
                    setPicking(false);
                    if (file) void importSettings(() => api.browseJson(file.path));
                  }}
                  onClose={() => setPicking(false)}
                  onSystem={() => {
                    setPicking(false);
                    importInputRef.current?.click();
                  }}
                />
              </Suspense>
            )}
            {transferNote && (
              <p className="tm-setting-desc" role="status" data-testid="advanced-transfer-note">
                {transferNote}
              </p>
            )}
            {transferError && <SectionError message={transferError} />}
          </SettingSubsection>

          <SettingSubsection
            title="Logs and diagnostics"
            description="Check recent activity logs or run a quick health check on this computer."
          >
            <div className="tm-setting-group">
              <div className="tm-setting-row-block">
                <div className="tm-setting-row-top">
                  <div className="tm-setting-copy">
                    <div className="tm-setting-label">Recent logs</div>
                    <p className="tm-setting-desc">
                      {logsData?.path ? logsData.path : "View recent lines from the local log file."}
                    </p>
                  </div>
                  <div className="tm-setting-actions">
                    {logsOpen && (
                      <button
                        type="button"
                        className="tm-btn-text"
                        disabled={logsLoading}
                        onClick={() => void fetchLogs()}
                      >
                        <RefreshCw size={13} strokeWidth={1.7} aria-hidden />
                        <span>{logsLoading ? "Refreshing…" : "Refresh"}</span>
                      </button>
                    )}
                    <button
                      type="button"
                      className="tm-btn-subtle"
                      aria-expanded={logsOpen}
                      onClick={toggleLogs}
                      data-testid="advanced-logs-toggle"
                    >
                      {logsOpen ? "Hide logs" : "Show logs"}
                    </button>
                  </div>
                </div>
                {logsError && <SectionError message={logsError} onRetry={() => void fetchLogs()} />}
                {logsOpen && !logsError && (
                  <pre className="tm-settings-pre" data-testid="advanced-logs-view">
                    {logsLoading && !logsData
                      ? "Loading logs…"
                      : logsData?.lines.length
                        ? logsData.lines.slice(-120).join("\n")
                        : "Nothing written to the log yet."}
                  </pre>
                )}
              </div>

              <div className="tm-setting-row-block">
                <div className="tm-setting-row-top">
                  <div className="tm-setting-copy">
                    <div className="tm-setting-label">System check</div>
                    <p className="tm-setting-desc">Verify local tools, permissions, and storage.</p>
                  </div>
                  <button
                    type="button"
                    className="tm-btn-subtle"
                    disabled={doctorLoading}
                    onClick={() => void runDiagnostics()}
                    data-testid="advanced-doctor-btn"
                  >
                    {doctorLoading ? "Checking…" : doctorReport ? "Run again" : "Run check"}
                  </button>
                </div>
                {doctorError && <SectionError message={doctorError} onRetry={() => void runDiagnostics()} />}
                {doctorReport && (
                  <div className="tm-settings-panel" data-testid="advanced-doctor-report">
                    {/* Frequency x cardinality: 1 user click x C doctor checks (typically <= 15). */}
                    {doctorReport.checks.length === 0 ? (
                      <p className="tm-setting-desc">No checks reported.</p>
                    ) : (
                      doctorReport.checks.map((c) => (
                        <div key={c.id} className="tm-setting-copy">
                          <div className="tm-setting-label">
                            <span>{c.label}</span>
                            <span
                              className={`tm-setting-status ${
                                c.status === "ok" ? "is-ok" : c.status === "fail" ? "is-warn" : ""
                              }`}
                            >
                              · {c.status === "ok" ? "OK" : c.status === "warn" ? "Warning" : "Needs attention"}
                            </span>
                          </div>
                          {c.detail && <p className="tm-setting-desc">{c.detail}</p>}
                        </div>
                      ))
                    )}
                  </div>
                )}
              </div>
            </div>
          </SettingSubsection>

          <SettingSubsection
            title="Updates"
            description="Check whether a newer version of Taskmaster is ready."
          >
            <div className="tm-setting-group">
              <div className="tm-setting-row-block">
                <div className="tm-setting-row-top">
                  <div className="tm-setting-copy">
                    <div className="tm-setting-label">
                      Taskmaster{currentVersion ? ` ${currentVersion}` : ""}
                    </div>
                    <p className="tm-setting-desc" role="status" data-testid="advanced-update-status">
                      {updateState === "idle" && "Not checked yet."}
                      {updateState === "checking" && "Checking for updates…"}
                      {updateState === "latest" &&
                        `Up to date${webUpdate?.latest_version ? ` (${webUpdate.latest_version})` : ""}.`}
                      {updateState === "available" &&
                        `Update available: ${desktopUpdate?.version ?? webUpdate?.latest_version ?? "newer release"}.`}
                      {updateState === "installing" && installText(updateProgress)}
                      {updateState === "done" && (updateNote ?? "Update installed.")}
                      {updateState === "check-failed" && "The check did not finish."}
                      {updateState === "install-failed" && "The update was not installed."}
                    </p>
                  </div>
                  <div className="tm-setting-actions">
                    {updateState === "available" && (desktop || webUpdate?.asset_url) && (
                      <button
                        type="button"
                        className="tm-btn-accent"
                        onClick={() => void applyUpdate()}
                        data-testid="advanced-update-install"
                      >
                        Install update
                      </button>
                    )}
                    <button
                      type="button"
                      className="tm-btn-subtle"
                      disabled={updateState === "checking" || updateState === "installing"}
                      onClick={() => void runUpdateCheck()}
                      data-testid="advanced-update-check"
                    >
                      Check for updates
                    </button>
                  </div>
                </div>
                {updateState === "installing" && (
                  <progress
                    className="tm-update-progress"
                    aria-label="Update download"
                    max={updateProgress?.total || undefined}
                    value={updateProgress?.total ? updateProgress.downloaded : undefined}
                    data-testid="advanced-update-progress"
                  />
                )}
                {updateError && <SectionError message={updateError} onRetry={() => void runUpdateCheck()} />}
              </div>
            </div>
          </SettingSubsection>
        </>
      )}

      <div className="tm-settings-foot">
        <a
          href="/studio/settings?tab=operations"
          className="tm-settings-studio-link"
          data-testid="advanced-more-studio"
        >
          More in Studio
        </a>
      </div>
    </div>
  );
}

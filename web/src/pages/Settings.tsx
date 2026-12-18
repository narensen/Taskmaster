import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  Bell,
  Bookmark,
  Cpu,
  Keyboard,
  Monitor,
  Palette,
  Plug,
  Search,
  ShieldCheck,
  Wrench,
  type LucideIcon,
} from "lucide-react";
import { APPROVAL_MODES, approvalLabel } from "../format";
import { api, server, type ApprovalMode, setServer, setToken, type RoleName } from "../api";
type DaemonSettings = Awaited<ReturnType<typeof api.settings>>;
import { loadEditors, useEditors } from "../paths";
import { setPrefs, usePrefs } from "../prefs";
import { ROLES } from "../roles";
import { RoleMark } from "../marks";
import { ProviderPicker } from "../components/ProviderPicker";
import { SelectMenu } from "../components/SelectMenu";
import { DiagnosticsStorageSection } from "../components/DiagnosticsStorageSection";
import { CredProxyPricingSection } from "../components/CredProxyPricingSection";
import { ThemeEditorPanel } from "../components/ThemeEditorPanel";
import { SUPPORTED_LOCALES, type LocaleCode } from "../i18n";
import { ALL_ROLES, rememberChoice, savedChoice } from "../rolechoice";
import { useCachedLoad, useHealth, useProviders, useSettings, queryClient, keys as qk } from "../query";
import { allowNotifications, chime, tick } from "../notify";
import { SHORTCUTS } from "../shell/Shortcuts";
import type { RoleDefault } from "../prefs";
import { Hosts } from "../settings/Hosts";
import {
  OperationsSection,
  RemoteMeshSection,
  SchedulesSection,
  WebhookNotificationsSection,
} from "../settings/OpsPanels";
import { WebAccessSection } from "../settings/WebAccessSection";
import { ComputerSettingsPanel } from "../components/ComputerSettingsPanel";
import { UserMemoryPanel } from "../components/UserMemoryPanel";
import { Problem, Switch } from "../ui";
import "./Settings.css";
import { Link, navigate } from "../router";
import { toast } from "../overlay";
import { appVersion, checkForUpdate, installUpdate, isDesktop, type AvailableUpdate } from "../desktop";

type TabId = "permissions" | "agents" | "computer" | "memory" | "connection" | "tools" | "operations" | "appearance" | "alerts" | "help";

interface TabDef {
  id: TabId;
  label: string;
  note: string;
  icon: LucideIcon;
  items: [string, string][];
}

const TABS: TabDef[] = [
  {
    id: "agents",
    label: "Agents",
    note: "Choose who works on this project and how runs finish.",
    icon: Cpu,
    items: [
      ["providers-for-each-role", "Providers for each role"],
      ["time-limit", "Agent time limit"],
      ["settle", "Settling runs"],
      ["labs", "Labs"],
      ["checker", "Mid-tier checker"],
      ["code-mode", "Code Mode"],
    ],
  },
  {
    id: "permissions",
    label: "Permissions",
    note: "Decide what agents can do and what data can leave this computer.",
    icon: ShieldCheck,
    items: [
      ["tool-approvals", "Tool approvals"],
      ["sandbox", "Worker sandbox"],
      ["web-access", "Web access"],
      ["rsi", "Error reports"],
      ["telemetry", "Telemetry"],
    ],
  },
  {
    id: "appearance",
    label: "Appearance",
    note: "Chat send behavior, motion, density, theme, text size, diff layout, and workspace modules.",
    icon: Palette,
    items: [
      ["chat", "Chat"],
      ["motion", "Motion"],
      ["density", "Density"],
      ["theme", "Theme"],
      ["dark-surface-tone", "Dark surface tone"],
      ["ade-studio", "ADE Studio"],
      ["run-view", "Run view"],
      ["theme-studio", "Theme & colors"],
      ["language", "Language"],
      ["text-size", "Text size"],
      ["diff-layout", "Diff layout"],
      ["personal-assistant-bots", "Personal Assistant & Bots"],
    ],
  },
  {
    id: "alerts",
    label: "Alerts",
    note: "Desktop notifications, daemon webhooks, and sound.",
    icon: Bell,
    items: [
      ["notifications", "Notifications"],
      ["daemon-alerts", "Daemon webhooks"],
      ["sound", "Sound"],
      ["voice", "Voice"],
    ],
  },
  {
    id: "computer",
    label: "Computer",
    note: "Manage desktop access and defaults for routines.",
    icon: Monitor,
    items: [["computer-use", "Local computer use"], ["computer-settings", "Computer & Routines"]],
  },
  {
    id: "memory",
    label: "Memory",
    note: "Personal facts, preferences, contacts & Supabase sync.",
    icon: Bookmark,
    items: [["user-memory", "Personal User Memory"]],
  },
  {
    id: "connection",
    label: "Connection",
    note: "Account, daemon address, project path, and Commons.",
    icon: Plug,
    items: [
      ["account", "Account"],
      ["daemon-address", "Daemon address"],
      ["project-path", "Project path"],
      ["commons", "Commons"],
    ],
  },
  {
    id: "tools",
    label: "Tools",
    note: "Editor, search, source control, MCP servers, logs, and export.",
    icon: Wrench,
    items: [
      ["editor", "Editor"],
      ["search", "Search endpoint"],
      ["source-control", "Source control"],
      ["mcp-servers", "Connectors"],
      ["custom-mcp", "Custom MCP server"],
      ["logs", "Logs"],
      ["settings-file", "Settings file"],
    ],
  },
  {
    id: "operations",
    label: "Operations",
    note: "Model scorecard, scheduled runs, remote mesh, spend, and GC.",
    icon: Activity,
    items: [
      ["scorecard", "Model scorecard"],
      ["schedules", "Scheduled runs"],
      ["remote-mesh", "Remote mesh"],
      ["diagnostics", "SnapShot, Processes & Storage"],
      ["proxy-pricing", "Credential Proxy & Model Pricing"],
      ["operations", "Spend, GC & egress"],
    ],
  },
  {
    id: "help",
    label: "Help",
    note: "Updates and keyboard shortcuts.",
    icon: Keyboard,
    items: [["updates", "Updates"], ["keybindings", "Keybindings"]],
  },
];

const SECTION_TO_TAB = new Map(TABS.flatMap(t => t.items.map(([id]) => [id, t.id] as const)));

function readCategory() {
  const requested = new URLSearchParams(window.location.search).get("tab");
  const anchor = window.location.hash.slice(1);
  const owner = SECTION_TO_TAB.get(anchor);
  const tab = owner ?? TABS.find(t => t.id === requested)?.id ?? "agents";
  return { tab, section: owner ? anchor : "" };
}

const KEYS: [string, string][] = [
  ...SHORTCUTS.flatMap((g) => g.items.map(([label, combo]) => [combo.join(" "), label] as [string, string])),
  ["Enter / Shift+Enter", "Send, or break the line, in the composer"],
  ["↑ / ↓", "Recall earlier prompts in an empty composer"],
  ["⌘-click / Ctrl-click", "Preview a path word in the side panel"],
  ["Right-click or long-press", "Open, Open with, Reveal in folder, Copy path, Copy path with line"],
];

const slug = (title: string) => title.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");

function Updates() {
  const [version, setVersion] = useState<string | null>(null);
  const [state, setState] = useState<"idle" | "checking" | "latest" | "available" | "installing" | "failed">("idle");
  const [update, setUpdate] = useState<AvailableUpdate | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [failedAction, setFailedAction] = useState<"check" | "install" | null>(null);
  const check = async () => {
    setState("checking");
    setError(null);
    setFailedAction(null);
    try {
      const found = await checkForUpdate();
      setUpdate(found);
      setState(found ? "available" : "latest");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setFailedAction("check");
      setState("failed");
    }
  };
  useEffect(() => {
    void appVersion().then(setVersion).catch(() => setVersion("unknown"));
    void check();
  }, []);
  const install = async () => {
    setState("installing");
    setError(null);
    setFailedAction(null);
    try {
      await installUpdate();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setFailedAction("install");
      setState("failed");
    }
  };
  const showUpdate = state === "available" || (state === "failed" && failedAction === "install");
  return (
    <Section id="updates" title="Updates" note="New versions come from the project's GitHub releases. Each installer is checked against the signing key built into this app before it is installed.">
      <div className="update-box" data-testid="updates" aria-live="polite">
        <div className="row gap wrap">
          <span>
            This is Taskmaster <span className="mono">{version ?? "…"}</span>.
          </span>
          {state === "checking" && (
            <span className="muted">
              <span className="spin" aria-hidden /> Checking
            </span>
          )}
          {state === "latest" && <span className="muted">It is the newest release.</span>}
          {showUpdate && update && <span className="strong">Update available: {update.version}</span>}
          <span className="grow" />
          <button type="button" className="small" onClick={() => void check()} disabled={state === "checking" || state === "installing"}>
            Check for updates
          </button>
        </div>
        {showUpdate && update && (
          <div className="update-notes">
            {update.date && <div className="muted small">Released {update.date.slice(0, 10)}</div>}
            {update.notes && <pre className="update-notes-text">{update.notes}</pre>}
            <button type="button" className="primary small" onClick={() => void install()}>
              Install and restart
            </button>
          </div>
        )}
        {state === "installing" && (
          <div className="muted small">
            <span className="spin" aria-hidden /> Downloading and checking the signature; Taskmaster restarts when it is installed.
          </div>
        )}
        <Problem error={error} onRetry={() => void (failedAction === "install" ? install() : check())} />
      </div>
    </Section>
  );
}

function DaemonUpdates() {
  const [repo, setRepo] = useState("narensen/Taskmaster");
  const [prerelease, setPrerelease] = useState(false);
  const [state, setState] = useState<"idle" | "checking" | "latest" | "available" | "installing" | "done" | "failed">("idle");
  const [info, setInfo] = useState<Awaited<ReturnType<typeof api.checkUpdate>> | null>(null);
  const [applied, setApplied] = useState<Awaited<ReturnType<typeof api.applyUpdate>> | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [failedAction, setFailedAction] = useState<"check" | "apply" | null>(null);
  const busy = state === "checking" || state === "installing";

  const editOptions = () => {
    setError(null);
    setFailedAction(null);
    if (state === "latest" || state === "available" || state === "done" || state === "failed") setState("idle");
  };

  const check = async () => {
    setState("checking");
    setError(null);
    setApplied(null);
    setFailedAction(null);
    try {
      const found = await api.checkUpdate({ repo: repo.trim() || undefined, prerelease });
      setInfo(found);
      setState(found.update_available ? "available" : "latest");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setFailedAction("check");
      setState("failed");
    }
  };

  const apply = async () => {
    setState("installing");
    setError(null);
    setFailedAction(null);
    try {
      const res = await api.applyUpdate({ repo: repo.trim() || undefined, prerelease });
      setApplied(res);
      setState("done");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setFailedAction("apply");
      setState("failed");
    }
  };

  const showUpdate = Boolean(info?.update_available) && (state === "available" || (state === "failed" && failedAction === "apply"));

  return (
    <Section
      id="updates"
      title="Updates"
      note="Check GitHub Releases and update tm-daemon, taskmaster, and the bundled web app in place (verified against SHA256SUMS.txt) without reinstalling."
    >
      <div className="update-box" data-testid="daemon-updates" aria-live="polite">
        <div className="row gap wrap">
          <span className="row gap small">
            <strong>Taskmaster</strong>
            <span className="settings-ver-chip mono">{info?.current_version ?? "daemon"}</span>
          </span>
          {state === "idle" && <span className="muted">Not checked yet.</span>}
          {state === "checking" && (
            <span className="muted">
              <span className="spin" aria-hidden /> Checking GitHub…
            </span>
          )}
          {state === "latest" && info && (
            <span className="muted">Up to date ({info.latest_version}).</span>
          )}
          {showUpdate && info && (
            <span className="strong">Update available: {info.latest_version}</span>
          )}
          {state === "done" && applied && (
            <span className="strong">
              Updated {applied.updated_from} → {applied.updated_to} ({applied.verified_sha256 ? "SHA-256 verified" : "installed"}). Restart tm-daemon to apply.
            </span>
          )}
          <span className="grow" />
          <button
            type="button"
            className="small"
            onClick={() => void check()}
            disabled={busy}
          >
            Check for updates
          </button>
        </div>
        <div className="row gap wrap" style={{ marginTop: 8 }}>
          <input
            className="mono small"
            style={{ minWidth: 220 }}
            value={repo}
            disabled={busy}
            onChange={(e) => { setRepo(e.target.value); editOptions(); }}
            placeholder="owner/repo"
            aria-label="GitHub repository for updates"
          />
          <label className="small muted row gap" style={{ cursor: "pointer" }}>
            <input
              type="checkbox"
              checked={prerelease}
              disabled={busy}
              onChange={(e) => { setPrerelease(e.target.checked); editOptions(); }}
            />
            <span>Include pre-releases</span>
          </label>
        </div>
        {showUpdate && info && (
          <div className="update-notes">
            {info.published_at && <div className="muted small">Released {info.published_at.slice(0, 10)}</div>}
            {info.notes && <pre className="update-notes-text">{info.notes}</pre>}
            <button
              type="button"
              className="primary small"
              disabled={!info.asset_url || busy}
              onClick={() => void apply()}
            >
              {info.asset_url ? "Update now" : "No release tarball for this platform"}
            </button>
          </div>
        )}
        {state === "installing" && (
          <div className="muted small">
            <span className="spin" aria-hidden /> Downloading release tarball, verifying SHA-256, and updating binaries in place…
          </div>
        )}
        <Problem error={error} onRetry={() => void (failedAction === "apply" ? apply() : check())} />
      </div>
    </Section>
  );
}

function ComputerUseSection() {
  const loaded = useCachedLoad(qk.computerStatus, api.computerStatus, 30_000);
  const caps = loaded.data;
  const [busy, setBusy] = useState(false);
  const [mutError, setMutError] = useState<string | null>(null);
  const error = mutError ?? (loaded.error && "Couldn’t check desktop access.");

  const toggle = async (next: boolean) => {
    setBusy(true);
    setMutError(null);
    try {
      const updated = await api.setComputerUse(next);
      loaded.setData(updated);
      toast(updated.enabled ? "Local computer use enabled" : "Local computer use disabled");
    } catch {
      setMutError("Couldn’t change desktop access. Try the switch again.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Section
      id="computer-use"
      title="Local computer use"
      note="Agents can see your screen, use the mouse and keyboard, switch windows and access the clipboard."
    >
      <div className="update-box" data-testid="computer-use-section">
        <div className="row gap wrap">
          <div className="row gap">
            <Switch
              on={Boolean(caps?.enabled)}
              disabled={busy || !caps}
              label="Allow agents to see the screen and control cursor and keyboard"
              onChange={(next) => void toggle(next)}
            />
            <span className="strong">Allow desktop control</span>
          </div>
          {loaded.loading && !caps && <span className="muted small" role="status">Checking desktop access…</span>}
        </div>
        {caps && (
          <details className="small muted">
            <summary>{caps.install_hint ? "Missing desktop tools" : "Desktop tools"}</summary>
            Backends: screen <code className="mono">{caps.screenshot_backend ?? "missing"}</code> · cursor{" "}
            <code className="mono">{caps.pointer_backend ?? "missing"}</code> · keyboard{" "}
            <code className="mono">{caps.keyboard_backend ?? "missing"}</code> · windows{" "}
            <code className="mono">{caps.window_backend ?? "missing"}</code> · clipboard{" "}
            <code className="mono">{caps.clipboard_backend ?? "missing"}</code>
            {caps.install_hint && <p>Install missing tools with <code className="mono">{caps.install_hint}</code></p>}
          </details>
        )}
        <Problem error={error} onRetry={loaded.error ? () => void loaded.reload() : undefined} />
      </div>
    </Section>
  );
}

function Logs() {
  const logs = useCachedLoad(qk.logs, api.logs, 15_000);
  const [refreshing, setRefreshing] = useState(false);
  const refresh = async () => {
    setRefreshing(true);
    try {
      await logs.reload();
    } finally {
      setRefreshing(false);
    }
  };
  const loading = logs.loading && !logs.data;
  return (
    <Section id="logs" title="Logs" note="The daemon writes here. A terminal you started it from shows the same lines.">
      <div className="row gap wrap">
        <span className="muted small break">{logs.data?.path ?? (logs.error ? "Log file unavailable." : loading ? "Checking log file…" : "No log file yet.")}</span>
        <button type="button" className="ghost small" disabled={refreshing} aria-busy={refreshing} onClick={() => void refresh()}>
          {refreshing ? <><span className="spin" aria-hidden /> Refreshing…</> : "Refresh"}
        </button>
      </div>
      <pre className="log-view" data-testid="daemon-log">
        {logs.data?.lines.length ? logs.data.lines.join("\n") : loading ? "Loading…" : logs.error ? "Couldn’t load the log." : "Nothing written yet."}
      </pre>
      <Problem error={logs.error} onRetry={() => void refresh()} />
    </Section>
  );
}

function SettingsFile({ onImported }: { onImported: (next: DaemonSettings) => void }) {
  const file = useRef<HTMLInputElement>(null);
  const [armed, setArmed] = useState(false);
  const [busy, setBusy] = useState<"export" | "import" | "reset" | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!armed) return;
    const timer = window.setTimeout(() => setArmed(false), 5000);
    return () => window.clearTimeout(timer);
  }, [armed]);

  const download = async () => {
    setError(null);
    setBusy("export");
    try {
      const exported = await api.exportSettings();
      const blob = new Blob([JSON.stringify(exported.settings, null, 2) + "\n"], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const link = document.createElement("a");
      link.href = url;
      link.download = "taskmaster-settings.json";
      link.click();
      URL.revokeObjectURL(url);
      toast("Settings exported", exported.note);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(null);
    }
  };
  const read = async (list: FileList | null) => {
    const picked = list?.[0];
    if (!picked) return;
    setError(null);
    setBusy("import");
    try {
      const text = await picked.text();
      const parsed = JSON.parse(text) as unknown;
      const body = parsed && typeof parsed === "object" && "settings" in parsed ? (parsed as { settings: unknown }).settings : parsed;
      onImported(await api.importSettings(body));
      void queryClient.invalidateQueries();
      toast("Settings imported", "Tokens in the file were not required. Host connections stay in their own file.");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(null);
    }
  };
  const reset = async () => {
    if (!armed) {
      setArmed(true);
      return;
    }
    setError(null);
    setBusy("reset");
    try {
      onImported(await api.resetSettings());
      void queryClient.invalidateQueries();
      setArmed(false);
      toast("Choices reset", "The git project is still here.");
    } catch (err) {
      setArmed(false);
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(null);
    }
  };
  return (
    <Section
      id="settings-file"
      title="Settings file"
      note="Export leaves tokens out. Host connections are kept in their own file and are not in this one. Reset forgets role, editor, approval, checker, code mode, and telemetry choices. It does not delete the git project."
    >
      <div className="settings-transfer" data-testid="settings-transfer">
        <button type="button" className="small" disabled={busy !== null} onClick={() => void download()}>
          {busy === "export" ? <><span className="spin" aria-hidden /> Exporting…</> : "Export"}
        </button>
        <button type="button" className="small" disabled={busy !== null} onClick={() => file.current?.click()}>
          {busy === "import" ? <><span className="spin" aria-hidden /> Importing…</> : "Import"}
        </button>
        <input
          ref={file}
          type="file"
          accept="application/json,.json"
          className="sr-only"
          aria-label="Settings file to import"
          onChange={(e) => {
            void read(e.target.files);
            e.target.value = "";
          }}
        />
        <button type="button" className="ghost small" disabled={busy !== null} onClick={() => void reset()}>
          {busy === "reset" ? <><span className="spin" aria-hidden /> Resetting…</> : armed ? "Click again to reset" : "Reset choices"}
        </button>
        {armed && <span className="muted small" role="status">Click again within 5 seconds to reset choices.</span>}
      </div>
      <Problem error={error} />
    </Section>
  );
}

function Section({ id, title, children, note }: { id?: string; title: string; children: React.ReactNode; note?: string }) {
  return (
    <section className="settings-section" id={id ?? slug(title)} aria-labelledby={`h-${id ?? slug(title)}`}>
      <div className="settings-head">
        <h2 className="section-title" id={`h-${id ?? slug(title)}`}>
          {title}
        </h2>
        {note && <p className="muted small">{note}</p>}
      </div>
      <div className="settings-body">{children}</div>
    </section>
  );
}

const pct = (n: number) => `${Math.round(n * 100)}%`;

/** What each harness and model has cost and delivered across recent runs, from their ledgers. */
function ModelScorecardSection() {
  const card = useCachedLoad(qk.scorecard, api.scorecard, 30_000);
  const models = card.data?.models ?? [];
  const struggling = new Set(card.data?.struggling ?? []);
  return (
    <Section
      id="scorecard"
      title="Model scorecard"
      note="From the cost ledgers of the last 50 runs here. First pass is the share of units a model built without a repair. The recommended worker passes at least 85% first time, over 3 units or more, for the least cost and time. A model under 50% needs a repair more often than not."
    >
      <div data-testid="model-scorecard">
        {card.error && !card.data ? (
          <Problem error="The scorecard is not available from this daemon." onRetry={() => void card.reload()} />
        ) : card.loading && !card.data ? (
          <p className="muted small" role="status">Loading…</p>
        ) : models.length === 0 ? (
          <p className="muted small">No runs yet. The scorecard fills in as runs finish.</p>
        ) : (
          <>
            {card.data?.recommended_worker && (
              <p className="small" data-testid="scorecard-recommended">
                Recommended worker: <span className="badge good">{card.data.recommended_worker}</span>
              </p>
            )}
            <div className="settings-table-scroll" role="region" aria-label="Model scorecard table" tabIndex={0}>
              <table className="table small scorecard-table">
                <thead>
                  <tr>
                    <th scope="col">Model</th>
                    <th scope="col" className="num">Calls</th>
                    <th scope="col" className="num">First pass</th>
                    <th scope="col" className="num">Cache hits</th>
                    <th scope="col" className="num">Avg cost</th>
                    <th scope="col" className="num">Avg time</th>
                  </tr>
                </thead>
                <tbody>
                  {models.map((m) => (
                    <tr key={m.key}>
                      <td>
                        {m.key}
                        {struggling.has(m.key) && (
                          <>
                            {" "}
                            <span className="badge bad" data-testid="scorecard-struggling">
                              Needs repairs
                            </span>
                          </>
                        )}
                      </td>
                      <td className="num">{m.calls}</td>
                      <td className="num">{m.units_built > 0 ? pct(m.first_pass_rate) : "–"}</td>
                      <td className="num">{pct(m.cache_hit_rate)}</td>
                      <td className="num">{m.priced_calls > 0 ? `$${m.avg_usd_per_call.toFixed(3)}` : "–"}</td>
                      <td className="num">{`${m.avg_seconds.toFixed(1)}s`}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            <p className="muted small">{`${card.data?.runs_sampled ?? 0} runs sampled`}</p>
          </>
        )}
      </div>
    </Section>
  );
}

/** The agent time limits offered, with the one in the settings file if it is another. */
function limitChoices(current: number): number[] {
  const offered = [0, 600, 1200, 1800, 3600];
  return offered.includes(current) ? offered : [0, ...[...offered.slice(1), current].sort((a, b) => a - b)];
}

function limitLabel(secs: number): string {
  if (secs === 0) return "No limit";
  if (secs % 3600 === 0) return secs === 3600 ? "1 hour" : `${secs / 3600} hours`;
  if (secs % 60 === 0) return `${secs / 60} minutes`;
  return `${secs} seconds`;
}

function Keys({ text }: { text: string }) {
  const parts = text.split(" / ");
  return (
    <span className="keys">
      {parts.map((p, i) => (
        <span key={i} className="keys-alt">
          {i > 0 && <span className="muted"> or </span>}
          <kbd>{p}</kbd>
        </span>
      ))}
    </span>
  );
}

function ProjectYamlCard() {
  const cfg = useCachedLoad(qk.projectConfig, api.projectConfig, 30_000);
  const [busy, setBusy] = useState(false);

  const generate = async () => {
    setBusy(true);
    try {
      await api.generateProjectConfig(false);
      toast("Created taskmaster.yaml");
      cfg.reload();
    } catch (err) {
      toast("Could not create taskmaster.yaml", err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const approve = async () => {
    if (!cfg.data?.hash) return;
    setBusy(true);
    try {
      await api.trustProjectConfig(cfg.data.hash);
      toast("Approved taskmaster.yaml commands");
      cfg.reload();
    } catch (err) {
      toast("Could not approve commands", err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const d = cfg.data;
  if (cfg.loading && !d) return <div className="muted small">Checking taskmaster.yaml…</div>;
  if (cfg.error) return <Problem error={cfg.error} onRetry={cfg.reload} />;
  if (!d) return null;

  return (
    <div className="yaml-card" data-testid="project-yaml">
      <div className="row between gap wrap">
        <div>
          <strong className="small">taskmaster.yaml</strong>
          <div className="muted small">
            {!d.exists
              ? "Not present. Create one to define worktree setup, preview, test, shared directories and copied .env files."
              : d.error
                ? `Parse error: ${d.error}`
                : !d.has_commands
                  ? "Loaded (no commands to approve)."
                  : d.trusted
                    ? "Loaded and approved for this file hash."
                    : "Loaded — commands need approval before runs execute them."}
          </div>
        </div>
        <div className="row gap">
          {!d.exists && (
            <button type="button" className="small" disabled={busy} onClick={() => void generate()}>
              {busy ? "Creating…" : "Create from this project"}
            </button>
          )}
          {d.exists && d.has_commands && !d.trusted && (
            <button type="button" className="primary small" disabled={busy} onClick={() => void approve()}>
              {busy ? "Approving…" : "Approve commands"}
            </button>
          )}
        </div>
      </div>
      {d.exists && d.config && (
        <dl className="small muted" style={{ display: "grid", gridTemplateColumns: "auto 1fr", gap: "4px 12px", margin: "10px 0 0" }}>
          {d.config.setup && (<><dt>setup</dt><dd className="mono" style={{ margin: 0 }}>{d.config.setup}</dd></>)}
          {d.config.preview && (<><dt>preview</dt><dd className="mono" style={{ margin: 0 }}>{d.config.preview}</dd></>)}
          {d.config.test && (<><dt>test</dt><dd className="mono" style={{ margin: 0 }}>{d.config.test}</dd></>)}
          {d.config.shared && d.config.shared.length > 0 && (<><dt>shared</dt><dd className="mono" style={{ margin: 0 }}>{d.config.shared.join(", ")}</dd></>)}
          {d.config.copy && d.config.copy.length > 0 && (<><dt>copy</dt><dd className="mono" style={{ margin: 0 }}>{d.config.copy.join(", ")}</dd></>)}
          {d.config.archive && (<><dt>archive</dt><dd className="mono" style={{ margin: 0 }}>{d.config.archive}</dd></>)}
          {d.config.hooks && d.config.hooks.length > 0 && (
            <>
              <dt>hooks</dt>
              <dd className="mono" style={{ margin: 0 }} data-testid="project-yaml-hooks">
                {d.config.hooks.map((h) => `${h.event}:${h.name} (${h.fail_mode})`).join(", ")}
              </dd>
            </>
          )}
        </dl>
      )}
      <ProjectExtrasBlock payload={d} onReload={() => void cfg.reload()} />
    </div>
  );
}

function projectExtras(value?: import("../api").ProjectExtras) {
  return {
    ...value,
    actions: value?.actions ?? [],
    tracked_folders: value?.tracked_folders ?? [],
    branch_naming: value?.branch_naming ?? { mode: "repo_conventions" },
  };
}

function ProjectExtrasBlock({ payload, onReload }: { payload: import("../api").ProjectConfigPayload; onReload: () => void }) {
  // Older daemons omit empty collections, including after saving or importing.
  const [extras, setExtras] = useState(() => projectExtras(payload.extras));
  const [lastSaved, setLastSaved] = useState(() => projectExtras(payload.extras));
  const [saving, setSaving] = useState(false);
  const [newActionName, setNewActionName] = useState("");
  const [newActionCmd, setNewActionCmd] = useState("");
  const [newFolderPath, setNewFolderPath] = useState("");
  const [runningId, setRunningId] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);
  const [actionOut, setActionOut] = useState<string | null>(null);

  useEffect(() => {
    const next = projectExtras(payload.extras);
    setExtras(next);
    setLastSaved(next);
  }, [payload.extras]);

  const saveExtras = async (next: import("../api").ProjectExtras) => {
    setSaving(true);
    try {
      const saved = await api.saveProjectExtras(next);
      const normalized = projectExtras(saved.extras);
      setExtras(normalized);
      setLastSaved(normalized);
      onReload();
      toast("Saved project extras");
      return true;
    } catch (err) {
      setExtras(lastSaved);
      toast("Save failed", err instanceof Error ? err.message : String(err));
      return false;
    } finally {
      setSaving(false);
    }
  };

  return (
    <div style={{ marginTop: 14, paddingTop: 12, borderTop: "1px solid var(--line)" }}>
      <div className="row between gap wrap">
        <div>
          <strong className="small">Project actions, tracked folders & branch rules</strong>
          <div className="muted small">Compatible with `t3.json` scripts, multi-repo worktrees, and custom branch prefixes.</div>
        </div>
        {payload.t3_json_available && (
          <button
            type="button"
            className="small"
            disabled={importing || saving}
            aria-busy={importing}
            onClick={() => {
              setImporting(true);
              void api.importT3Actions().then((r) => {
                const next = projectExtras(r.extras);
                setExtras(next);
                setLastSaved(next);
                toast("Imported actions from t3.json");
              }).catch((err) => toast("Import failed", String(err))).finally(() => setImporting(false));
            }}
          >
            {importing ? <><span className="spin" aria-hidden /> Importing…</> : "Import from t3.json"}
          </button>
        )}
      </div>

      <div className="row gap wrap" style={{ marginTop: 8 }}>
        <select
          aria-label="Branch naming mode"
          disabled={saving}
          value={extras.branch_naming.mode}
          onChange={(e) => void saveExtras({ ...extras, branch_naming: { ...extras.branch_naming, mode: e.target.value } })}
        >
          <option value="repo_conventions">Repo conventions</option>
          <option value="static_prefix">Static branch prefix</option>
          <option value="semantic">Semantic branch naming</option>
          <option value="custom">Custom branch instructions</option>
        </select>
        {extras.branch_naming.mode === "static_prefix" && (
          <input
            aria-label="Static branch prefix"
            disabled={saving}
            placeholder="e.g. feat/"
            value={extras.branch_naming.prefix ?? ""}
            onChange={(e) => setExtras((x) => ({ ...x, branch_naming: { ...x.branch_naming, prefix: e.target.value } }))}
            onBlur={() => void saveExtras(extras)}
          />
        )}
        <label className="small muted row" style={{ gap: 6 }}>
          <input
            type="checkbox"
            disabled={saving}
            checked={!!extras.branch_naming.start_from_origin}
            onChange={(e) => void saveExtras({ ...extras, branch_naming: { ...extras.branch_naming, start_from_origin: e.target.checked } })}
          />
          Start new worktrees from origin
        </label>
      </div>

      {extras.actions.length > 0 && (
        <div className="row gap wrap" style={{ marginTop: 8 }}>
          {extras.actions.map((act) => (
            <button
              key={act.id}
              type="button"
              className="chip"
              disabled={runningId === act.id}
              title={act.command}
              onClick={() => {
                setRunningId(act.id);
                void api.runProjectAction(act.id).then((r) => {
                  setActionOut(`${act.name}: exit ${r.exit_code ?? 0}\n${(r.stdout || r.stderr || "(no output)").trim()}`);
                  toast(r.ok ? `${act.name} succeeded` : `${act.name} failed`);
                }).catch((e) => toast("Action error", String(e))).finally(() => setRunningId(null));
              }}
            >
              {runningId === act.id ? `Running ${act.name}…` : act.name}
            </button>
          ))}
        </div>
      )}
      {actionOut && (
        <pre className="small mono" style={{ marginTop: 8, padding: 8, border: "1px solid var(--line)", maxHeight: 160, overflow: "auto" }}>
          {actionOut}
        </pre>
      )}
      <div className="row gap wrap" style={{ marginTop: 8 }}>
        <input aria-label="New action name" disabled={saving} placeholder="Action name" value={newActionName} onChange={(e) => setNewActionName(e.target.value)} />
        <input aria-label="New action command" disabled={saving} className="grow" placeholder="Shell command (e.g. npm run lint)" value={newActionCmd} onChange={(e) => setNewActionCmd(e.target.value)} />
        <button
          type="button"
          className="small"
          disabled={saving || !newActionName.trim() || !newActionCmd.trim()}
          onClick={() => {
            const next = {
              ...extras,
              actions: [
                ...extras.actions,
                { id: `act-${Date.now().toString(36)}`, name: newActionName.trim(), command: newActionCmd.trim() },
              ],
            };
            void saveExtras(next).then((ok) => {
              if (ok) {
                setNewActionName("");
                setNewActionCmd("");
              }
            });
          }}
        >
          Add action
        </button>
      </div>

      <div className="row gap wrap" style={{ marginTop: 8 }}>
        <input
          aria-label="Tracked folder path"
          disabled={saving}
          className="grow"
          placeholder="Add tracked folder path (multi-repo worktree)"
          value={newFolderPath}
          onChange={(e) => setNewFolderPath(e.target.value)}
        />
        <button
          type="button"
          className="small"
          disabled={saving || !newFolderPath.trim()}
          onClick={() => {
            const p = newFolderPath.trim();
            const name = p.split("/").filter(Boolean).pop() ?? p;
            const next = { ...extras, tracked_folders: [...extras.tracked_folders, { path: p, name }] };
            void saveExtras(next).then((ok) => {
              if (ok) setNewFolderPath("");
            });
          }}
        >
          Add folder
        </button>
      </div>
      {extras.tracked_folders.length > 0 && (
        <div className="row gap wrap" style={{ marginTop: 6 }}>
          {extras.tracked_folders.map((tf) => (
            <span key={tf.path} className="chip small mono" title={tf.path}>
              {tf.name}
              <button
                type="button"
                className="icon"
                disabled={saving}
                aria-label={`Remove ${tf.name}`}
                onClick={() => void saveExtras({ ...extras, tracked_folders: extras.tracked_folders.filter((x) => x.path !== tf.path) })}
              >
                ×
              </button>
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

const ConnectionTab = memo(function ConnectionTab({ daemon, loading }: { daemon: DaemonSettings | undefined; loading: boolean }) {
  const p = usePrefs();
  const health = useHealth();
  const [address, setAddress] = useState(server());
  const [other, setOther] = useState({ url: "", token: "" });
  const unavailable = loading ? "Loading…" : "Unavailable";

  return (
    <>
      <Section title="Account">
        <div className="row between gap wrap">
          <div>
            <div>Signed in on this device{health.data ? ` · by ${health.data.auth.methods.join(" or ")}` : ""}.</div>
            <div className="muted small">The pairing token is kept in this browser and never shown again.</div>
          </div>
          <button type="button" className="ghost" onClick={() => setToken(null)}>
            Sign out
          </button>
        </div>
      </Section>

      <Section title="Daemon address" note="Other daemons are kept in this browser and appear as cards in the gallery.">
        <form
          className="row gap wrap"
          onSubmit={(e) => {
            e.preventDefault();
            const next = address.trim();
            setServer(next);
            setAddress(next);
            toast("Daemon address saved", next || window.location.origin);
          }}
        >
          <input className="grow" aria-label="Daemon address" value={address} onChange={(e) => setAddress(e.target.value)} placeholder={`${window.location.origin} (this page's own server)`} />
          <button type="submit" className="small">Save</button>
        </form>
        <div className="muted small">
          Now: {server() || window.location.origin}
          {health.data && ` · v${health.data.version}`}
        </div>
        <ul className="plain-list">
          {p.daemons.map((d) => (
            <li key={d.url} className="row between gap wrap">
              <span className="clip">{d.url}</span>
              <span className="row gap">
                <button
                  type="button"
                  className="icon"
                  aria-label={`${d.pinned ? "Unpin" : "Pin"} saved daemon ${d.url}`}
                  onClick={() => setPrefs({ daemons: p.daemons.map((x) => (x.url === d.url ? { ...x, pinned: !x.pinned } : x)) })}
                >
                  {d.pinned ? "unpin" : "pin"}
                </button>
                <button
                  type="button"
                  className="icon"
                  aria-label={`Remove saved daemon ${d.url}`}
                  onClick={() => setPrefs({ daemons: p.daemons.filter((x) => x.url !== d.url) })}
                >
                  remove
                </button>
              </span>
            </li>
          ))}
        </ul>
        <form
          className="row gap wrap daemon-add"
          onSubmit={(e) => {
            e.preventDefault();
            const url = other.url.trim().replace(/\/+$/, "");
            if (!url) return;
            setPrefs({ daemons: [...p.daemons.filter((d) => d.url !== url), { url, token: other.token.trim() || null, pinned: false }] });
            setOther({ url: "", token: "" });
            toast("Daemon added", url);
          }}
        >
          <input className="grow" aria-label="Another daemon's address" placeholder="Another daemon, http://100.x.y.z:8737" value={other.url} onChange={(e) => setOther({ ...other, url: e.target.value })} />
          <input type="password" aria-label="Its token" placeholder="its token (optional)" value={other.token} onChange={(e) => setOther({ ...other, token: e.target.value })} />
          <button type="submit" className="small" disabled={!other.url.trim()}>Add</button>
        </form>
      </Section>

      <Section title="Project path" note="Switch git repositories live via ⌘K (or the TitleBar switcher), or launch directly with tm-daemon serve <project>.">
        <div className="break">{daemon?.project ?? unavailable}</div>
        <ProjectYamlCard />
      </Section>

      <Section title="Commons" note={`Set in ${daemon?.config ?? daemon?.config_default ?? ".taskmaster/config.json"}; a change needs a config edit and a restart.`}>
        <div className="break">{daemon?.commons ?? unavailable}</div>
        <div className="muted small">
          {daemon ? (daemon.commons_remote ? "Shared with a remote Commons." : "Not shared with a remote Commons.") : ""} Records are kept as{" "}
          {daemon?.store ?? unavailable}.
        </div>
      </Section>
    </>
  );
});

function EditorSection() {
  const p = usePrefs();
  const { list: editorList, fallback } = useEditors();
  const [rescanning, setRescanning] = useState(false);
  const rescan = async () => {
    setRescanning(true);
    try {
      await loadEditors(true);
    } finally {
      setRescanning(false);
    }
  };
  const options = [
    { value: "", label: `automatic (${editorList.find((e) => e.id === fallback)?.name ?? fallback})` },
    ...editorList.filter((e) => e.installed).map((e) => ({ value: e.id, label: e.name })),
  ];
  return (
    <Section title="Editor" note="A path word opens in this editor, on the machine that holds the project.">
      <div className="row gap wrap">
        <SelectMenu ariaLabel="Default editor" value={p.editor ?? ""} onChange={(v) => setPrefs({ editor: v || null })} options={options} />
        <button type="button" className="ghost small" disabled={rescanning} aria-busy={rescanning} onClick={() => void rescan()}>
          {rescanning ? <><span className="spin" aria-hidden /> Rescanning…</> : "Rescan"}
        </button>
      </div>
      <ul className="editor-list small" data-testid="editors">
        {editorList.map((e) => (
          <li key={e.id} className={e.installed ? "strong" : "muted"}>
            {e.name} <span className="muted">{e.command}</span> {e.installed ? "· installed" : "· not found"}
          </li>
        ))}
      </ul>
    </Section>
  );
}

const ToolsTab = memo(function ToolsTab({ onImported }: { onImported: (next: DaemonSettings) => void }) {
  const p = usePrefs();
  const [endpoint, setEndpoint] = useState(p.searchEndpoint);
  return (
    <>
      <EditorSection />

      <Section id="search" title="Search endpoint" note="Daemon web search calls use this endpoint. Empty = the daemon default (local SearXNG at http://127.0.0.1:8888/search?format=json&q={q}). Use {q} for the query, or it is added as ?q=. Kept in this browser.">
        <form
          className="row gap"
          onSubmit={(e) => {
            e.preventDefault();
            setPrefs({ searchEndpoint: endpoint.trim() });
            toast(endpoint.trim() ? "Search endpoint saved" : "Search endpoint removed");
          }}
        >
          <input className="grow" aria-label="Search endpoint" placeholder="empty = http://127.0.0.1:8888/search?format=json&q={q}" value={endpoint} onChange={(e) => setEndpoint(e.target.value)} />
          <button type="submit" className="small">Save</button>
        </form>
      </Section>

      <Section
        id="source-control"
        title="Source control"
        note="Connect a git host to create a repository and push this project. A signed-in gh or glab is used on its own. Otherwise paste a token. Tokens stay on this machine. Draft pull request still uses gh."
      >
        <Hosts />
      </Section>

      <Link to="/connectors">Manage connectors</Link>
      <Logs />
      <SettingsFile onImported={onImported} />
    </>
  );
});

const OperationsTab = memo(function OperationsTab() {
  return (
    <>
      <ModelScorecardSection />
      <SchedulesSection />
      <RemoteMeshSection />
      <DiagnosticsStorageSection />
      <CredProxyPricingSection />
      <OperationsSection />
    </>
  );
});

type ChoiceOption<T extends string | number> = {
  value: T;
  label: string;
  content?: React.ReactNode;
  disabled?: boolean;
};

/** A segmented radio group with roving focus and arrow-key selection. */
function ChoiceGroup<T extends string | number>({
  value,
  options,
  onChange,
  ariaLabel,
  testId,
  className = "seg",
  activeClass = true,
  disabled = false,
}: {
  value: T | undefined;
  options: ChoiceOption<T>[];
  onChange: (next: T) => void;
  ariaLabel: string;
  testId?: string;
  className?: string;
  activeClass?: boolean;
  disabled?: boolean;
}) {
  const selectedIndex = Math.max(0, options.findIndex((option) => option.value === value));
  const onKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (disabled || event.altKey || event.ctrlKey || event.metaKey) return;
    let next: number | null = null;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") next = (selectedIndex + 1) % options.length;
    else if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = (selectedIndex - 1 + options.length) % options.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = options.length - 1;
    if (next === null) return;
    const option = options[next];
    if (!option || option.disabled) return;
    event.preventDefault();
    onChange(option.value);
    event.currentTarget.querySelectorAll<HTMLButtonElement>(':scope > button[role="radio"]')[next]?.focus();
  };
  return (
    <div className={className} role="radiogroup" aria-label={ariaLabel} data-testid={testId} onKeyDown={onKeyDown}>
      {options.map((option, index) => {
        const selected = option.value === value;
        return (
          <button
            key={String(option.value)}
            type="button"
            role="radio"
            aria-checked={selected}
            className={activeClass && selected ? "on" : undefined}
            tabIndex={index === selectedIndex ? 0 : -1}
            disabled={disabled || option.disabled}
            onClick={() => onChange(option.value)}
          >
            {option.content ?? option.label}
          </button>
        );
      })}
    </div>
  );
}

const AppearanceTab = memo(function AppearanceTab() {
  const p = usePrefs();
  const themeValue = p.theme === "dark" ? "dark" : p.lightFinish === "gold" ? "gold" : "light";
  return (
    <>
      <Section title="Theme">
        <ChoiceGroup
          className="theme-gallery"
          activeClass={false}
          ariaLabel="Theme"
          value={themeValue}
          options={([["dark", "Dark"], ["light", "Light"], ["gold", "White Gold"]] as const).map(([id, label]) => ({
            value: id,
            label,
            content: (
              <>
                <span aria-hidden className={`theme-scene scene-${id}`}><i /><i /><i /></span>
                <span>{label}</span>
              </>
            ),
          }))}
          onChange={(id) => setPrefs({ theme: id === "dark" ? "dark" : "light", lightFinish: id === "dark" ? p.lightFinish : id === "gold" ? "gold" : "plain" })}
        />
      </Section>

      <Section title="Dark surface tone" note="Choose a near-black background or a softer charcoal gray.">
        <ChoiceGroup
          testId="surface-tone-picker"
          ariaLabel="Dark surface tone"
          value={p.surfaceTone ?? "obsidian"}
          options={([["obsidian", "Obsidian"], ["slate", "Soft Slate"]] as const).map(([tone, label]) => ({
            value: tone,
            label,
            content: (
              <>
                <span className={`tone-sample surface-${tone}`} aria-hidden />
                {label}
              </>
            ),
          }))}
          onChange={(tone) => setPrefs({ surfaceTone: tone })}
        />
      </Section>

      <Section title="Chat" note="What Enter does in a running run's composer. Ctrl/Cmd+Enter always does the other.">
        <ChoiceGroup
          ariaLabel="While a run works"
          value={p.chatSendMode ?? "queue"}
          options={([["queue", "Queue for next turn"], ["steer", "Steer active run"]] as const).map(([value, label]) => ({ value, label }))}
          onChange={(value) => setPrefs({ chatSendMode: value })}
        />
      </Section>

      <Section title="Motion" note="The system's reduced-motion setting always wins.">
        <label className="check">
          <input type="checkbox" checked={p.motion} onChange={(e) => setPrefs({ motion: e.target.checked })} />
          Motion on
        </label>
      </Section>

      <Section title="Density">
        <ChoiceGroup
          ariaLabel="Density"
          value={p.density}
          options={(["comfortable", "compact"] as const).map((d) => ({ value: d, label: d }))}
          onChange={(d) => setPrefs({ density: d })}
        />
      </Section>

      <Section id="ade-studio" title="ADE Studio" note="Keep the sidebar focused on Bots & Computer, or keep ADE Studio (Runs, Reviews, Files, Knowledge) expanded on the left.">
        <ChoiceGroup
          testId="sidebar-focus-picker"
          ariaLabel="ADE Studio sidebar"
          value={p.showCoding ? "expanded" : "focused"}
          options={[
            { value: "focused", label: "Bots & Computer" },
            { value: "expanded", label: "Expand ADE Studio" },
          ]}
          onChange={(value) => setPrefs({ showCoding: value === "expanded" })}
        />
      </Section>

      <Section title="Run view" note="Choose whether to open a live preview alongside a run.">
        <ChoiceGroup
          testId="workspace-mode-picker"
          ariaLabel="Workspace complexity"
          value={p.workspaceMode ?? "studio"}
          options={([["studio", "Standard"], ["focused", "Preview first"]] as const).map(([value, label]) => ({ value, label }))}
          onChange={(value) => setPrefs({ workspaceMode: value })}
        />
      </Section>

      <Section title="Text size" note="Choose the interface text size. Browser zoom works independently.">
        <ChoiceGroup
          testId="font-scale-picker"
          ariaLabel="Text size"
          value={p.fontScale}
          options={([13, 14, 15, 16] as const).map((sz) => ({ value: sz, label: `${sz}px` }))}
          onChange={(sz) => setPrefs({ fontScale: sz })}
        />
      </Section>

      <Section title="Diff layout" note="Applies across Files, Attempts and Review.">
        <ChoiceGroup
          ariaLabel="Default diff layout"
          value={p.diffStyle}
          options={(["unified", "split"] as const).map((mode) => ({ value: mode, label: mode }))}
          onChange={(mode) => setPrefs({ diffStyle: mode })}
        />
      </Section>

      <Section
        title="Personal Assistant & Bots"
        note="Turn off for a focused coding-only workspace. Hides Bots, Routines, and the Floating Orb from the sidebar; direct links still work."
      >
        <div className="row between gap">
          <span>Show Personal Assistant and Bots</span>
          <Switch
            on={p.showBots !== false}
            label="Show Personal Assistant and Bots"
            testId="toggle-bots-mode"
            onChange={(on) => setPrefs({ showBots: on })}
          />
        </div>
      </Section>

      <Section id="theme-studio" title="Theme & colors" note="Customize surfaces and syntax highlighting.">
        <ThemeEditorPanel />
      </Section>

      <Section title="Language" note="Interface language and RTL direction (11 locales supported).">
        <select
          aria-label="Interface language"
          data-testid="locale-selector"
          value={p.locale ?? "en"}
          onChange={(e) => setPrefs({ locale: e.target.value as LocaleCode })}
        >
          {SUPPORTED_LOCALES.map((loc) => (
            <option key={loc.code} value={loc.code}>
              {loc.label} ({loc.code}){loc.rtl ? " · RTL" : ""}
            </option>
          ))}
        </select>
      </Section>
    </>
  );
});

function VoiceSection() {
  const [status, setStatus] = useState<import("../api").VoiceStatusView | null>(null);
  const [state, setState] = useState<"loading" | "ready" | "error">("loading");
  const load = async () => {
    setState("loading");
    try {
      setStatus(await api.voiceStatus());
      setState("ready");
    } catch {
      setStatus(null);
      setState("error");
    }
  };
  useEffect(() => {
    void load();
  }, []);
  return (
    <Section title="Voice" note="Dictation uses a cloud key when one is set, then a local whisper.cpp or faster-whisper. Replies can be read aloud.">
      {state === "loading" ? (
        <p className="muted small" role="status">Checking this machine…</p>
      ) : state === "error" || !status ? (
        <Problem error="Couldn’t check voice support on this machine." onRetry={() => void load()} />
      ) : (
        <div className="stack small" style={{ gap: 4 }} data-testid="voice-status">
          <div>
            Offline speech-to-text:{" "}
            <strong>{status.ready ? `ready (${status.engine})` : status.engine ? `${status.engine} found, no model` : "not installed"}</strong>
          </div>
          {!status.ready && (
            <div className="muted">
              Install whisper.cpp and put a <code>ggml-*.bin</code> model in <code className="mono">{status.models_dir}</code>.
            </div>
          )}
          {status.models.length > 0 && <div className="muted mono">{status.models.join(", ")}</div>}
          <div>
            Read-aloud voice: <strong>{status.tts ?? "browser speech"}</strong>
            {!status.ffmpeg && <span className="muted"> · ffmpeg missing, so recordings are sent to whisper unconverted</span>}
          </div>
        </div>
      )}
    </Section>
  );
}

const AlertsTab = memo(function AlertsTab() {
  const p = usePrefs();
  return (
    <>
      <Section title="Notifications" note="When a run finishes, fails, or waits on you, and the window is not in front. Clicking one opens the run.">
        <div className="row between gap">
          <span>Desktop notifications</span>
          <Switch
            on={p.notify}
            label="Desktop notifications"
            onChange={(on) => {
              setPrefs({ notify: on });
              if (on) void allowNotifications().then((ok) => !ok && toast("Notifications are blocked", "Allow them for this app in your system settings."));
            }}
          />
        </div>
      </Section>

      <WebhookNotificationsSection />

      <Section title="Sound" note="Quiet chimes made in the browser. Off unless you turn them on.">
        <div className="row between gap">
          <span>Completion chime</span>
          <span className="row gap">
            <button type="button" className="ghost small" onClick={tick}>
              Play it
            </button>
            <Switch on={p.sound} label="Completion chime" onChange={(on) => (setPrefs({ sound: on }), on && tick())} />
          </span>
        </div>
        <div className="row between gap" style={{ marginTop: 8 }}>
          <span>Needs-you chime</span>
          <Switch on={p.attentionSound} label="Needs-you chime" onChange={(on) => (setPrefs({ attentionSound: on }), on && chime("bell"))} />
        </div>
        <div style={{ marginTop: 8 }}>
          <ChoiceGroup
            ariaLabel="Completion chime sound"
            value={p.chime}
            options={(["tick", "bell", "soft"] as const).map((name) => ({ value: name, label: name }))}
            onChange={(name) => {
              setPrefs({ chime: name });
              chime(name);
            }}
          />
        </div>
      </Section>

      <VoiceSection />
    </>
  );
});

const HelpTab = memo(function HelpTab() {
  return (
    <Section title="Keybindings">
      <table className="table small">
        <tbody>
          {KEYS.map(([k, what]) => (
            <tr key={k}>
              <td className="nowrap">
                <Keys text={k} />
              </td>
              <td>{what}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </Section>
  );
});

type SettingsSource = { data: DaemonSettings | undefined; setData: (next: DaemonSettings) => void };

const AgentsTab = memo(function AgentsTab({ daemon }: { daemon: SettingsSource }) {
  const roleProviders = useProviders();
  const saved = savedChoice(daemon.data);
  const roleSaveSeq = useRef(0);
  const saveRole = (role: RoleName, pick: RoleDefault | null) => {
    const seq = ++roleSaveSeq.current;
    const before = daemon.data;
    const next = { ...saved };
    if (pick) next[role] = pick;
    else delete next[role];
    if (before) {
      queryClient.setQueryData(qk.settings, {
        ...before,
        roles: { ...before.roles, [role]: pick?.harness },
        models: { ...before.models, [role]: pick?.model ?? null },
      });
    }
    const request = pick ? rememberChoice(next) : api.setRoleDefaults({ roles: { [role]: "" } });
    request.then(
      (settings) => {
        if (seq === roleSaveSeq.current) queryClient.setQueryData(qk.settings, settings);
        toast(
          pick ? "Saved for this project" : "Choice forgotten",
          `${ROLES.find((r) => r.id === role)?.label}: ${pick ? pick.harness + (pick.model ? ` · ${pick.model}` : "") : "no provider"}`,
          2500,
        );
      },
      () => {
        if (seq === roleSaveSeq.current && before) queryClient.setQueryData(qk.settings, before);
        toast("Couldn’t save the provider. Try again.");
      },
    );
  };

  return (
    <>
      <Section title="Providers for each role" note="These defaults apply to new runs in this project. You can change them for a single run.">
        <Problem error={roleProviders.error && "Couldn’t load providers."} onRetry={() => void roleProviders.refetch()} />
        <div className="role-table">
          {ALL_ROLES.map((role) => {
            const meta = ROLES.find((r) => r.id === role)!;
            return (
              <div key={role} className="role-line">
                <span className="role-line-name">
                  <RoleMark role={role} size={13} />
                  {meta.label}
                </span>
                <span className="role-line-hint">{meta.hint}</span>
                <ProviderPicker label={`${meta.label} provider`} providers={roleProviders.data ?? []} loading={roleProviders.isLoading} value={saved[role] ?? null} onChange={(pick) => saveRole(role, pick)} />
                {saved[role] && (
                  <button type="button" className="ghost small" aria-label={`Clear ${meta.label} provider`} onClick={() => saveRole(role, null)}>
                    Clear
                  </button>
                )}
              </div>
            );
          })}
        </div>
      </Section>

      {daemon.data && (
        <Section
          id="time-limit"
          title="Agent time limit"
          note="Limit each agent call or let it run until it finishes."
        >
          <div className="row gap small" data-testid="time-limit">
            <span className="muted">Stop an agent after</span>
            <SelectMenu
              ariaLabel="Agent time limit"
              value={String(daemon.data.agents?.timeout_secs ?? 0)}
              onChange={(v) => {
                const secs = Number(v);
                void api.setAgentTimeout(secs).then(
                  (next) => {
                    daemon.setData(next);
                    toast("Agent time limit saved", secs === 0 ? "No limit for new runs" : `${limitLabel(secs)} for new runs`);
                  },
                  () => toast("Couldn’t save this setting. Try again."),
                );
              }}
              options={limitChoices(daemon.data.agents?.timeout_secs ?? 0).map((secs) => ({
                value: String(secs),
                label: limitLabel(secs),
              }))}
            />
          </div>
        </Section>
      )}

      {daemon.data && (
        <Section
          id="settle"
          title="Settling runs"
          note="Settling stops the preview and removes leftover worktrees. A new message reopens the run."
        >
          <div className="row gap wrap small" data-testid="settle-settings">
            <div className="row gap">
              <span className="muted">After a merge, wait</span>
              <SelectMenu
                ariaLabel="Minutes after a merge"
                value={String(daemon.data.settle?.after_merge_mins ?? 60)}
                onChange={(v) =>
                  void api.setSettle({ settle_after_merge_mins: Number(v) }).then(
                    (next) => daemon.setData(next),
                    () => toast("Couldn’t save this setting. Try again."),
                  )
                }
                options={[0, 15, 60, 240, 1440].map((m) => ({
                  value: String(m),
                  label: m === 0 ? "no time" : m < 60 ? `${m} minutes` : m === 60 ? "1 hour" : m < 1440 ? `${m / 60} hours` : "1 day",
                }))}
              />
            </div>
            <div className="row gap">
              <span className="muted">Settle any run idle for</span>
              <SelectMenu
                ariaLabel="Days idle"
                value={String(daemon.data.settle?.idle_days ?? 7)}
                onChange={(v) =>
                  void api.setSettle({ settle_idle_days: Number(v) }).then(
                    (next) => daemon.setData(next),
                    () => toast("Couldn’t save this setting. Try again."),
                  )
                }
                options={[0, 1, 3, 7, 14, 30].map((d) => ({
                  value: String(d),
                  label: d === 0 ? "never" : d === 1 ? "1 day" : `${d} days`,
                }))}
              />
            </div>
          </div>
        </Section>
      )}

      {daemon.data && (
        <Section id="labs" title="Labs" note="Features still being tried. Each is off until you turn it on.">
          <label className="row gap" data-testid="labs-suggest">
            <Switch
              on={daemon.data.labs?.suggest_next ?? false}
              label="Suggest the next message after a run finishes"
              onChange={(on) =>
                void api.setLabs({ labs_suggest_next: on }).then(
                  (next) => daemon.setData(next),
                  () => toast("Couldn’t save this setting. Try again."),
                )
              }
            />
            <span className="muted small">One small call to the master's provider after each turn; Tab in the empty box takes it.</span>
          </label>
        </Section>
      )}

      {daemon.data && (
        <Section
          id="checker"
          title="Mid-tier checker"
          note="The mid model reviews large changes and UI changes after checks pass. It can request one repair per page."
        >
          <label className="row gap" data-testid="checker-setting">
            <Switch
              on={daemon.data.checker?.enabled ?? false}
              label="Check finished pages with the mid model"
              onChange={(on) =>
                void api.setChecker(on).then(
                  (next) => {
                    daemon.setData(next);
                    toast(on ? "The checker is on for new runs" : "The checker is off");
                  },
                  () => toast("Couldn’t save this setting. Try again."),
                )
              }
            />
            <span>{daemon.data.checker?.enabled ? "On: new runs get a second look per page" : "Off"}</span>
          </label>
        </Section>
      )}

      {daemon.data && (
        <Section
          id="code-mode"
          title="Code Mode"
          note="Let agents combine tool calls in JavaScript. The same permissions apply. Planners and reviewers keep read-only access."
        >
          <label className="row gap" data-testid="code-mode-setting">
            <Switch
              on={daemon.data.code_mode?.enabled ?? true}
              label="Use Code Mode for workers"
              onChange={(on) =>
                void api.setCodeMode(on).then(
                  (next) => {
                    daemon.setData(next);
                    toast(on ? "Code Mode is on for new runs" : "Code Mode is off");
                  },
                  () => toast("Couldn’t save this setting. Try again."),
                )
              }
            />
            <span>{daemon.data.code_mode?.enabled ? "On for new runs" : "Off"}</span>
          </label>
        </Section>
      )}

    </>
  );
});

const PermissionsTab = memo(function PermissionsTab({ daemon }: { daemon: SettingsSource }) {
  const [saving, setSaving] = useState(false);
  const savedPolicy = daemon.data?.approvals;
  const [policy, setPolicy] = useState<{ mode: ApprovalMode; timeout: string } | null>(null);
  const [policyError, setPolicyError] = useState<string | null>(null);
  const editingTimeout = useRef(false);
  useEffect(() => {
    if (savedPolicy && !editingTimeout.current) setPolicy({ mode: savedPolicy.mode, timeout: String(savedPolicy.timeout_secs) });
  }, [savedPolicy?.mode, savedPolicy?.timeout_secs]); // eslint-disable-line react-hooks/exhaustive-deps

  const savePolicy = (next: { mode: ApprovalMode; timeout: string }) => {
    setPolicy(next);
    const secs = Number(next.timeout);
    if (!Number.isInteger(secs) || secs < 1 || secs > 86400) {
      setPolicyError("Use a whole number of seconds from 1 to 86400.");
      return;
    }
    setPolicyError(null);
    if (savedPolicy && savedPolicy.mode === next.mode && savedPolicy.timeout_secs === secs) return;
    setSaving(true);
    api.setApprovals({ approvals: next.mode, approval_timeout_secs: secs }).then(
      (settings) => {
        daemon.setData(settings);
        toast("Tool approvals saved", `${approvalLabel(next.mode)}, denied after ${secs}s`);
      },
      () => {
        if (savedPolicy) setPolicy({ mode: savedPolicy.mode, timeout: String(savedPolicy.timeout_secs) });
        setPolicyError("Couldn’t save tool approvals. Your previous settings still apply.");
      },
    ).finally(() => setSaving(false));
  };

  return (
    <>
      {policy && (
        <Section
          title="Tool approvals"
          note="Choose which actions need your approval. Unanswered requests expire and are denied. Automatic safety checks always apply."
        >
          <div className="row gap wrap" data-testid="approval-policy">
            <ChoiceGroup
              ariaLabel="Approval mode"
              value={savedPolicy?.mode}
              disabled={saving}
              options={APPROVAL_MODES.map((m) => ({ value: m, label: approvalLabel(m) }))}
              onChange={(m) => savePolicy({ ...policy, mode: m })}
            />
            <label className="row gap small">
              <span className="muted">Deny after</span>
              <input
                type="number"
                min={1}
                max={86400}
                style={{ width: 90 }}
                disabled={saving}
                aria-label="Approval timeout in seconds"
                value={policy.timeout}
                onFocus={() => (editingTimeout.current = true)}
                onChange={(e) => setPolicy({ ...policy, timeout: e.target.value })}
                onKeyDown={(e) => e.key === "Enter" && (e.currentTarget as HTMLInputElement).blur()}
                onBlur={() => {
                  editingTimeout.current = false;
                  savePolicy(policy);
                }}
              />
              <span className="muted">seconds</span>
            </label>
          </div>
          <Problem error={policyError} />
          <label className="row gap" data-testid="approvals-master">
            <Switch
              disabled={saving}
              on={savedPolicy?.master_answers ?? false}
              label="Let the master answer a worker's low-risk questions"
              onChange={(on) => {
                setSaving(true);
                void api.setApprovals({ approvals_master_answers: on }).then(
                  daemon.setData,
                  () => toast("Couldn’t change who answers questions. Try again."),
                ).finally(() => setSaving(false));
              }}
            />
            <span>Let the master answer low-risk questions about tests, builds and installs. Deleting, publishing and system changes still need your approval.</span>
          </label>
        </Section>
      )}

      {daemon.data && (
        <Section
          id="sandbox"
          title="Worker sandbox"
          note="Builders can write to their worktree, temporary files and package caches. Claude Code workers cannot run shell commands."
        >
          {daemon.data.sandbox && !daemon.data.sandbox.available && (
            <p className="muted small" data-testid="sandbox-missing">
              Bubblewrap cannot run on this machine, so no worker gets a shell whatever is set here.
            </p>
          )}
          <label className="row gap" data-testid="sandbox-shell-setting">
            <Switch
              on={daemon.data.sandbox?.shell ?? true}
              label="Let builders run commands in the sandbox"
              onChange={(on) =>
                void api.setSandbox({ shell: on }).then(
                  (next) => {
                    daemon.setData(next);
                    toast(on ? "Builders can run commands in new runs" : "Builders get no shell in new runs");
                  },
                  () => toast("Couldn’t save this setting. Try again."),
                )
              }
            />
            <span>{daemon.data.sandbox?.shell ?? true ? "On: tests and installs run in the sandbox" : "Off: no commands"}</span>
          </label>
          <label className="row gap" data-testid="sandbox-indexes-setting">
            <Switch
              on={daemon.data.sandbox?.package_indexes ?? true}
              label="Let fetch tools reach package indexes"
              onChange={(on) =>
                void api.setSandbox({ package_indexes: on }).then(
                  (next) => {
                    daemon.setData(next);
                    toast(on ? "Fetches may reach PyPI, npm and crates.io" : "Fetches are refused");
                  },
                  () => toast("Couldn’t save this setting. Try again."),
                )
              }
            />
            <span>{daemon.data.sandbox?.package_indexes ?? true ? "On: PyPI, npm and crates.io only" : "Off"}</span>
          </label>
        </Section>
      )}

      <WebAccessSection />

      {daemon.data && (
        <Section
          id="rsi"
          title="Error reports"
          note="Offer to prepare a redacted GitHub issue after an error. You review it before sending."
        >
          <label className="row gap" data-testid="rsi-setting">
            <Switch
              on={daemon.data.rsi?.ask_on_error ?? true}
              label="Ask before pulling a GitHub issue on errors"
              onChange={(on) =>
                void api.setRsi({ ask_on_error: on }).then(
                  (next) => {
                    daemon.setData(next);
                    toast(on ? "Error prompts are on" : "Error prompts are off");
                  },
                  () => toast("Couldn’t save this setting. Try again."),
                )
              }
            />
            <span>
              {(daemon.data.rsi?.ask_on_error ?? true)
                ? `On — target ${daemon.data.rsi?.repo || "narensen/Taskmaster"}`
                : "Off"}
            </span>
          </label>
        </Section>
      )}

      {daemon.data && (
        <Section
          id="telemetry"
          title="Telemetry"
          note="Record anonymous counts locally. Sending requires an HTTPS address in TASKMASTER_TELEMETRY_URL. Counts exclude prompts, paths and tokens."
        >
          <label className="row gap" data-testid="telemetry-setting">
            <Switch
              on={daemon.data.telemetry?.enabled ?? false}
              label="Send anonymous counts"
              onChange={(on) =>
                void api.setTelemetry(on).then(
                  (next) => {
                    daemon.setData(next);
                    toast(on ? "Anonymous counts are on" : "Anonymous counts are off");
                  },
                  () => toast("Couldn’t save this setting. Try again."),
                )
              }
            />
            <span>{daemon.data.telemetry?.enabled ? "On. Nothing is sent until an https collector is configured." : "Off"}</span>
          </label>
        </Section>
      )}
    </>
  );
});

function prefetchTabData(id: TabId) {
  if (id === "tools") {
    void queryClient.prefetchQuery({ queryKey: qk.hosts, queryFn: api.hosts, staleTime: 30_000 });
    void queryClient.prefetchQuery({ queryKey: qk.logs, queryFn: api.logs, staleTime: 15_000 });
  } else if (id === "operations") {
    void queryClient.prefetchQuery({ queryKey: qk.scorecard, queryFn: api.scorecard, staleTime: 30_000 });
    void queryClient.prefetchQuery({ queryKey: qk.schedules, queryFn: api.schedules, staleTime: 30_000 });
    void queryClient.prefetchQuery({ queryKey: qk.monthlySpend, queryFn: () => api.monthlySpend(), staleTime: 30_000 });
  } else if (id === "connection") {
    void queryClient.prefetchQuery({ queryKey: qk.projectConfig, queryFn: api.projectConfig, staleTime: 30_000 });
  } else if (id === "alerts") {
    void queryClient.prefetchQuery({ queryKey: qk.notifications, queryFn: api.notifications, staleTime: 30_000 });
  }
}

export function Settings() {
  const [location, setLocation] = useState(readCategory);
  const { tab } = location;
  const [visited, setVisited] = useState(() => new Set([tab]));

  useEffect(() => {
    const sync = () => setLocation(readCategory());
    window.addEventListener("popstate", sync);
    window.addEventListener("hashchange", sync);
    return () => {
      window.removeEventListener("popstate", sync);
      window.removeEventListener("hashchange", sync);
    };
  }, []);

  const [filter, setFilter] = useState("");
  const [searchOpen, setSearchOpen] = useState(false);
  const [activeMatch, setActiveMatch] = useState(0);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const searchWrapRef = useRef<HTMLDivElement>(null);
  const pageRef = useRef<HTMLDivElement>(null);
  const roleSettings = useSettings();
  const { refetch } = roleSettings;
  const setDaemonData = useCallback((next: DaemonSettings) => {
    queryClient.setQueryData(qk.settings, next);
  }, []);
  const refetchSettings = useCallback(() => {
    void refetch();
  }, [refetch]);
  const daemon = useMemo(
    () => ({ data: roleSettings.data, setData: setDaemonData }),
    [roleSettings.data, setDaemonData],
  );

  const selectTab = (next: TabId, section = "") => {
    if (section === "mcp-servers" || section === "custom-mcp") {
      navigate(section === "custom-mcp" ? "/connectors?add=custom" : "/connectors");
      return;
    }
    const url = new URL(window.location.href);
    if (next === "agents") url.searchParams.delete("tab");
    else url.searchParams.set("tab", next);
    url.hash = section;
    window.history.replaceState(window.history.state, "", url);
    setLocation({ tab: next, section });
  };

  useEffect(() => {
    setVisited(prev => prev.has(tab) ? prev : new Set(prev).add(tab));
    const page = pageRef.current;
    if (!page) return;
    page.scrollTop = 0;
    if (!location.section) return;
    // Some sections appear only after the daemon returns their saved values.
    const focusSection = () => {
      const target = document.getElementById(location.section);
      if (!target || !page.contains(target)) return false;
      target.tabIndex = -1;
      target.focus({ preventScroll: true });
      target.scrollIntoView({ block: "start" });
      return true;
    };
    if (focusSection()) return;
    const observer = new MutationObserver(() => {
      if (focusSection()) observer.disconnect();
    });
    observer.observe(page, { childList: true, subtree: true });
    return () => observer.disconnect();
  }, [location, tab]);

  const activeTabDef = TABS.find((t) => t.id === tab) ?? TABS[0]!;
  const matches = useMemo(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return null;
    return TABS.flatMap((t) =>
      t.items
        .filter(([id, title]) => title.toLowerCase().includes(q) || id.includes(q) || t.label.toLowerCase().includes(q))
        .map(([id, title]) => ({ tabId: t.id, tabLabel: t.label, id, title })),
    );
  }, [filter]);
  const showMatches = searchOpen && matches !== null;
  const openMatch = (tabId: TabId, id: string) => {
    setFilter("");
    setSearchOpen(false);
    setActiveMatch(0);
    selectTab(tabId, id);
  };
  useEffect(() => {
    if (!showMatches) return;
    const onPointerDown = (event: PointerEvent) => {
      if (!searchWrapRef.current?.contains(event.target as Node)) setSearchOpen(false);
    };
    document.addEventListener("pointerdown", onPointerDown);
    return () => document.removeEventListener("pointerdown", onPointerDown);
  }, [showMatches]);

  return (
    <div ref={pageRef} className="page settings settings-modern">
      <header className="page-head settings-top-head">
        <div className="grow">
          <h1>Settings</h1>
          <p className="page-lede">{activeTabDef.note}</p>
        </div>
        <div
          className="settings-search-wrap"
          ref={searchWrapRef}
          onBlur={(event) => {
            if (!searchWrapRef.current?.contains(event.relatedTarget as Node | null)) setSearchOpen(false);
          }}
        >
          <div className="settings-filter settings-search-pill">
            <Search size={13} aria-hidden />
            <input
              ref={searchInputRef}
              type="search"
              value={filter}
              onChange={(e) => {
                setFilter(e.target.value);
                setSearchOpen(true);
                setActiveMatch(0);
              }}
              onFocus={() => {
                if (filter.trim()) setSearchOpen(true);
              }}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  if (showMatches) {
                    e.preventDefault();
                    setSearchOpen(false);
                  } else {
                    setFilter("");
                    searchInputRef.current?.blur();
                  }
                  return;
                }
                if (!matches || matches.length === 0) return;
                if (e.key === "ArrowDown") {
                  e.preventDefault();
                  setSearchOpen(true);
                  setActiveMatch((activeMatch + 1) % matches.length);
                } else if (e.key === "ArrowUp") {
                  e.preventDefault();
                  setSearchOpen(true);
                  setActiveMatch((activeMatch - 1 + matches.length) % matches.length);
                } else if (e.key === "Home" && showMatches) {
                  e.preventDefault();
                  setActiveMatch(0);
                } else if (e.key === "End" && showMatches) {
                  e.preventDefault();
                  setActiveMatch(matches.length - 1);
                } else if (e.key === "Enter") {
                  e.preventDefault();
                  const picked = matches[Math.min(activeMatch, matches.length - 1)] ?? matches[0]!;
                  openMatch(picked.tabId, picked.id);
                }
              }}
              placeholder="Find a setting…"
              aria-label="Find a setting"
              aria-expanded={showMatches}
              aria-controls="settings-search-results"
              aria-autocomplete="list"
            />
          </div>
          {showMatches && (
            <div id="settings-search-results" className="settings-search-pop" role="group" aria-label="Matching settings">
              {matches.length === 0 ? (
                <div className="muted small" style={{ padding: "8px 10px" }}>
                  No matching settings.
                </div>
              ) : (
                matches.map((m, index) => (
                  <button
                    key={m.id}
                    type="button"
                    className={`toc-jump ${index === activeMatch ? "is-active" : ""}`}
                    onMouseEnter={() => setActiveMatch(index)}
                    onClick={() => openMatch(m.tabId, m.id)}
                  >
                    <span>{m.title}</span>
                    <span className="muted">{m.tabLabel}</span>
                  </button>
                ))
              )}
            </div>
          )}
        </div>
      </header>

      <nav className="settings-bar-sticky" aria-label="Settings sections">
        <select className="settings-category" aria-label="Settings category" aria-controls="settings-panel" value={tab}
          onChange={event => selectTab(event.target.value as TabId)}>
          {TABS.map(t => <option key={t.id} value={t.id}>{t.label}</option>)}
        </select>
        <div className="settings-bar-tabs" role="tablist" aria-orientation="vertical" aria-label="Settings categories">
          {TABS.map((t) => {
            const Icon = t.icon;
            const active = tab === t.id;
            return (
              <button
                key={t.id}
                id={`settings-tab-btn-${t.id}`}
                type="button"
                role="tab"
                aria-selected={active}
                aria-controls="settings-panel"
                tabIndex={active ? 0 : -1}
                onKeyDown={event => {
                  const index = TABS.indexOf(t);
                  const next = { ArrowDown: (index + 1) % TABS.length, ArrowUp: (index + TABS.length - 1) % TABS.length,
                    Home: 0, End: TABS.length - 1 }[event.key];
                  if (next === undefined) return;
                  event.preventDefault();
                  event.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>("button")[next]?.focus();
                  selectTab(TABS[next]!.id);
                }}
                className={`settings-bar-tab ${active ? "on" : ""}`}
                data-testid={`settings-tab-${t.id}`}
                onMouseEnter={() => prefetchTabData(t.id)}
                onFocus={() => prefetchTabData(t.id)}
                onClick={() => selectTab(t.id)}
              >
                <Icon size={13} aria-hidden />
                <span>{t.label}</span>
              </button>
            );
          })}
        </div>
      </nav>

      <div className="settings-content-wrap">
        <div id="settings-panel" className="settings-main" role="tabpanel" aria-labelledby={`settings-tab-btn-${tab}`} aria-label={activeTabDef.label}>
          {["agents", "permissions", "connection"].includes(tab) && (
            roleSettings.isLoading ? <p role="status">Loading settings…</p> :
            <Problem error={roleSettings.error && "Couldn’t load project settings."} onRetry={refetchSettings} />
          )}
          {(tab === "permissions" || visited.has("permissions")) && (
            <div hidden={tab !== "permissions"} className="settings-tab-pane">
              <PermissionsTab daemon={daemon} />
            </div>
          )}
          {(tab === "agents" || visited.has("agents")) && (
            <div hidden={tab !== "agents"} className="settings-tab-pane">
              {daemon.data && <AgentsTab daemon={daemon} />}
            </div>
          )}
          {(tab === "computer" || visited.has("computer")) && (
            <div hidden={tab !== "computer"} className="settings-tab-pane">
              <ComputerUseSection />
              <section id="computer-settings" className="settings-section" aria-labelledby="h-computer-settings">
                <div className="settings-head">
                  <h2 className="section-title" id="h-computer-settings">Computer &amp; Routines</h2>
                  <p className="muted small">Choose models and safety checks for desktop tasks.</p>
                </div>
                <div className="settings-body">
                  <ComputerSettingsPanel />
                </div>
              </section>
            </div>
          )}
          {(tab === "memory" || visited.has("memory")) && (
            <div hidden={tab !== "memory"} className="settings-tab-pane">
              <section id="user-memory" className="settings-section" aria-labelledby="h-user-memory">
                <div className="settings-head">
                  <h2 className="section-title" id="h-user-memory">Personal User Memory</h2>
                  <p className="muted small">Save important things about you alone (preferences, contacts, timezone, habits). Synced across sessions and Supabase when connected.</p>
                </div>
                <div className="settings-body">
                  <UserMemoryPanel />
                </div>
              </section>
            </div>
          )}
          {(tab === "connection" || visited.has("connection")) && (
            <div hidden={tab !== "connection"} className="settings-tab-pane">
              <ConnectionTab daemon={daemon.data} loading={roleSettings.isLoading} />
            </div>
          )}
          {(tab === "tools" || visited.has("tools")) && (
            <div hidden={tab !== "tools"} className="settings-tab-pane">
              <ToolsTab onImported={setDaemonData} />
            </div>
          )}
          {(tab === "operations" || visited.has("operations")) && (
            <div hidden={tab !== "operations"} className="settings-tab-pane">
              <OperationsTab />
            </div>
          )}
          {(tab === "appearance" || visited.has("appearance")) && (
            <div hidden={tab !== "appearance"} className="settings-tab-pane">
              <AppearanceTab />
            </div>
          )}
          {(tab === "alerts" || visited.has("alerts")) && (
            <div hidden={tab !== "alerts"} className="settings-tab-pane">
              <AlertsTab />
            </div>
          )}
          {(tab === "help" || visited.has("help")) && (
            <div hidden={tab !== "help"} className="settings-tab-pane">
              {isDesktop() ? <Updates /> : <DaemonUpdates />}
              <HelpTab />
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

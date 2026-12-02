import { useEffect, useMemo, useRef, useState, type FormEvent, type MouseEvent } from "react";
import {
  AppWindow,
  ArrowUp,
  Camera,
  CornerDownRight,
  ExternalLink,
  Hand,
  History,
  Keyboard,
  Monitor,
  MousePointer2,
  Play,
  RefreshCw,
  Square,
  Trash2,
  Users,
} from "lucide-react";
import { api, type ProviderStatus } from "../api";
import { SelectMenu } from "../components/SelectMenu";
import { ProviderLogo } from "../providers/logos";
import { toast } from "../overlay";
import { useProviders, useSettings } from "../query";
import { startingChoice, suggestLineup } from "../rolechoice";

type ComputerSession = Awaited<ReturnType<typeof api.getComputerSession>>;
type ComputerSessionSummary = Awaited<ReturnType<typeof api.computerSessions>>["sessions"][number];

const QUICK_APPS = [
  { id: "cursor", label: "Cursor" },
  { id: "code", label: "VS Code" },
  { id: "google-chrome", label: "Chrome" },
  { id: "firefox", label: "Firefox" },
];

const QUICK_TASKS = [
  "Open Chrome and search YouTube for relaxing lo-fi beats",
  "Take a screenshot and summarize what is currently open on my screen",
  "Focus Cursor and check the active file",
];

export function Computer() {
  const settings = useSettings();
  const providers = useProviders();
  const [caps, setCaps] = useState<Awaited<ReturnType<typeof api.computerStatus>> | null>(null);
  const [toggling, setToggling] = useState(false);
  const [connectingWayland, setConnectingWayland] = useState(false);
  const [screen, setScreen] = useState<{ mime: string; data: string; info: string } | null>(null);
  const [capturing, setCapturing] = useState(false);
  const [urlInput, setUrlInput] = useState("");
  const [ytQuery, setYtQuery] = useState("");
  const [windows, setWindows] = useState<string[]>([]);
  const [taskPrompt, setTaskPrompt] = useState("");
  const [launching, setLaunching] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selectedProvider, setSelectedProvider] = useState("");
  const [selectedModel, setSelectedModel] = useState("");
  const userPicked = useRef(false);
  const [providerStatuses, setProviderStatuses] = useState<ProviderStatus[]>([]);
  const [sessions, setSessions] = useState<ComputerSessionSummary[]>([]);
  const [activeSession, setActiveSession] = useState<ComputerSession | null>(null);
  const [followUpPrompt, setFollowUpPrompt] = useState("");
  const [handoffNote, setHandoffNote] = useState("");
  const [resuming, setResuming] = useState(false);

  const installedProviders = useMemo(
    () => (providers.data ?? []).filter((p) => p.installed),
    [providers.data],
  );

  const statusById = useMemo(() => {
    const map = new Map<string, ProviderStatus>();
    for (const s of providerStatuses) map.set(s.id, s);
    return map;
  }, [providerStatuses]);

  useEffect(() => {
    if (userPicked.current || installedProviders.length === 0) return;
    const currentStatus = selectedProvider ? statusById.get(selectedProvider) : undefined;
    if (selectedProvider && currentStatus?.signed_in !== false) return;
    const signedIn = installedProviders.find((p) => statusById.get(p.id)?.signed_in === true);
    if (selectedProvider && !signedIn) return;
    const saved = startingChoice(settings.data);
    const suggested = suggestLineup(installedProviders);
    const initial =
      saved.worker ?? saved.master ?? suggested?.worker.pick ?? suggested?.master.pick ?? null;
    const picked =
      signedIn ||
      (initial?.harness && installedProviders.find((p) => p.id === initial.harness)) ||
      installedProviders[0];
    if (picked) {
      setSelectedProvider(picked.id);
      const defModel =
        (initial?.harness === picked.id && initial.model) ||
        picked.models.find((m) => m.default)?.id ||
        picked.models[0]?.id ||
        "";
      setSelectedModel(defModel);
    }
  }, [installedProviders, settings.data, selectedProvider, statusById]);

  const activeProvider = useMemo(
    () => installedProviders.find((p) => p.id === selectedProvider) ?? null,
    [installedProviders, selectedProvider],
  );

  const onProviderChange = (nextId: string) => {
    userPicked.current = true;
    setSelectedProvider(nextId);
    const p = installedProviders.find((item) => item.id === nextId);
    const defModel = p?.models.find((m) => m.default)?.id || p?.models[0]?.id || "";
    setSelectedModel(defModel);
  };

  const loadStatus = () => {
    void api.computerStatus().then(setCaps, (err) => setError(err instanceof Error ? err.message : String(err)));
  };

  const loadSessions = () => {
    void api.computerSessions().then(
      (res) => {
        setSessions(res.sessions);
        if (!activeSession && res.sessions[0]) {
          void api.getComputerSession(res.sessions[0].id).then(setActiveSession, () => {});
        }
      },
      () => {},
    );
  };

  useEffect(() => {
    loadStatus();
    loadSessions();
    void api.setup().then((res) => setProviderStatuses(res.providers), () => {});
  }, []);

  const inSandbox = activeSession?.status === "running" || activeSession?.status === "needs_human";

  useEffect(() => {
    if (!activeSession || (activeSession.status !== "running" && activeSession.status !== "needs_human")) return;
    const id = activeSession.id;
    const timer = window.setInterval(() => {
      void api.getComputerSession(id).then((next) => {
        setActiveSession(next);
        if (next.latest_screen) {
          setScreen(next.latest_screen);
        }
        if (next.status !== "running" && next.status !== "needs_human") {
          loadSessions();
        }
      }, () => {});
    }, 1200);
    return () => window.clearInterval(timer);
  }, [activeSession?.id, activeSession?.status]);

  const toggle = async (next: boolean) => {
    setToggling(true);
    setError(null);
    try {
      const updated = await api.setComputerUse(next);
      setCaps(updated);
      toast(updated.enabled ? "Computer access enabled" : "Computer access paused");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setToggling(false);
    }
  };

  const connectWayland = async () => {
    setConnectingWayland(true);
    setError(null);
    try {
      const res = await api.computerWaylandConnect();
      if (res.connected) {
        toast("Wayland cursor access granted", `${res.width}×${res.height}`);
        loadStatus();
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setConnectingWayland(false);
    }
  };

  const capture = async () => {
    setCapturing(true);
    setError(null);
    try {
      const shot = await api.computerScreen();
      setScreen(shot);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setCapturing(false);
    }
  };

  const act = async (body: Record<string, unknown>, doneToast?: string) => {
    setError(null);
    try {
      const res = await api.computerAct(body);
      if (doneToast) toast(doneToast, res.result);
      return res.result;
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      return null;
    }
  };

  const openUrl = async (e: FormEvent) => {
    e.preventDefault();
    const raw = urlInput.trim();
    if (!raw) return;
    const url = /^https?:\/\//i.test(raw) ? raw : `https://${raw}`;
    await act({ action: "open_url", url }, "Opened in browser");
    setUrlInput("");
  };

  const searchYouTube = async (e: FormEvent) => {
    e.preventDefault();
    const q = ytQuery.trim();
    if (!q) return;
    const url = `https://www.youtube.com/results?search_query=${encodeURIComponent(q)}`;
    await act({ action: "open_url", url }, `YouTube search: ${q}`);
    setYtQuery("");
  };

  const refreshWindows = async () => {
    const out = await act({ action: "windows" });
    if (out !== null) {
      setWindows(out.split("\n").map((l) => l.trim()).filter(Boolean));
    }
  };

  const onScreenClick = async (e: MouseEvent<HTMLImageElement>) => {
    const img = e.currentTarget;
    const rect = img.getBoundingClientRect();
    if (!rect.width || !rect.height || !img.naturalWidth || !img.naturalHeight) return;
    const x = Math.round(((e.clientX - rect.left) / rect.width) * img.naturalWidth);
    const y = Math.round(((e.clientY - rect.top) / rect.height) * img.naturalHeight);
    await act({ action: "click", x, y }, `Clicked (${x}, ${y})`);
    setTimeout(() => void capture(), 350);
  };

  const runComputerTask = async (e: FormEvent, parentSessionId?: string) => {
    e.preventDefault();
    const raw = parentSessionId ? followUpPrompt : taskPrompt;
    const prompt = raw.trim();
    if (!prompt) return;
    setLaunching(true);
    setError(null);
    try {
      if (!caps?.enabled) {
        const updated = await api.setComputerUse(true);
        setCaps(updated);
      }
      const harness = selectedProvider || activeProvider?.id || undefined;
      const model = selectedModel || undefined;
      const started = await api.startComputerSession({
        task: prompt,
        harness,
        model,
        parent_session_id: parentSessionId,
      });
      setActiveSession(started);
      if (parentSessionId) {
        setFollowUpPrompt("");
      } else {
        setTaskPrompt("");
      }
      loadSessions();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLaunching(false);
    }
  };

  const clearHistory = async () => {
    await api.clearComputerSessions();
    if (!inSandbox) setActiveSession(null);
    loadSessions();
    toast("Computer history cleared");
  };

  const resumeHandoff = async (e?: FormEvent) => {
    e?.preventDefault();
    if (!activeSession) return;
    setResuming(true);
    setError(null);
    try {
      const next = await api.resumeComputerSession(activeSession.id, handoffNote.trim() || undefined);
      setActiveSession(next);
      setHandoffNote("");
      toast("Control returned to Taskmaster");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setResuming(false);
    }
  };

  const stopSession = async () => {
    if (!activeSession) return;
    await api.cancelComputerSession(activeSession.id);
    const updated = await api.getComputerSession(activeSession.id);
    setActiveSession(updated);
    loadSessions();
  };

  return (
    <div
      className={`page computer-page ${inSandbox ? "computer-sandbox-active" : ""}`}
      data-testid="computer-page"
    >
      {inSandbox && activeSession && (
        <div className="computer-sandbox-bar" role="status" aria-live="polite">
          <div className="computer-sandbox-pill">
            <span
              className={`computer-running-dot ${
                activeSession.status === "needs_human" ? "dot-human" : "dot-live"
              }`}
              aria-hidden
            />
            <span className="strong">
              {activeSession.status === "needs_human"
                ? "Human Needed"
                : "Taskmaster Running"}
            </span>
          </div>
          <div className="row gap small">
            {activeSession.status === "needs_human" ? (
              <button type="button" className="primary small" disabled={resuming} onClick={() => void resumeHandoff()}>
                <Play size={11} /> {resuming ? "Resuming…" : "Done"}
              </button>
            ) : (
              <button type="button" className="ghost small" onClick={() => void stopSession()}>
                <Square size={11} /> Stop
              </button>
            )}
          </div>
        </div>
      )}

      <div className={inSandbox ? "computer-sandbox-inner" : "computer-standard-inner"}>
        <header className="computer-head">
          <div className="row gap">
            <Monitor size={18} strokeWidth={1.75} aria-hidden />
            <h1>Computer</h1>
            <span className="muted small">Team of desktop &amp; browser agents inside a live sandbox</span>
          </div>
          <div className="row gap">
            {caps?.wayland && (
              <button
                type="button"
                className={caps.wayland_remote_connected ? "ghost small" : "small"}
                disabled={!caps.enabled || connectingWayland}
                onClick={() => void connectWayland()}
                title="Grant native GNOME Wayland RemoteDesktop cursor & keyboard control"
              >
                <MousePointer2 size={12} aria-hidden />
                <span>
                  {connectingWayland
                    ? "Waiting for system dialog…"
                    : caps.wayland_remote_connected
                      ? "Wayland cursor connected"
                      : "Grant Wayland cursor"}
                </span>
              </button>
            )}
            <label className="row gap small" style={{ cursor: "pointer" }}>
              <input
                type="checkbox"
                checked={Boolean(caps?.enabled)}
                disabled={toggling || !caps}
                onChange={(e) => void toggle(e.target.checked)}
              />
              <span className="strong">{caps?.enabled ? "Enabled" : "Disabled"}</span>
            </label>
          </div>
        </header>

        {caps && (
          <div className="computer-backends small muted">
            <span>screen: <code className="mono">{caps.screenshot_backend ?? "missing"}</code></span>
            <span>
              cursor:{" "}
              <code className="mono">
                {caps.pointer_backend ?? "missing"}
                {caps.pointer_backend === "wayland-portal"
                  ? caps.wayland_remote_connected
                    ? " (connected)"
                    : " (click Grant Wayland cursor)"
                  : ""}
              </code>
            </span>
            <span>keyboard: <code className="mono">{caps.keyboard_backend ?? "missing"}</code></span>
            <span>windows: <code className="mono">{caps.window_backend ?? "missing"}</code></span>
            <span>clipboard: <code className="mono">{caps.clipboard_backend ?? "missing"}</code></span>
            {caps.install_hint && (
              <span className="computer-install-hint">
                Install: <code className="mono">{caps.install_hint}</code>
              </span>
            )}
          </div>
        )}

        <form className="computer-task-form" onSubmit={(e) => void runComputerTask(e)}>
          <div className="computer-task-row">
            <input
              className="grow"
              value={taskPrompt}
              onChange={(e) => setTaskPrompt(e.target.value)}
              placeholder="Tell Taskmaster what to do on your computer (e.g. open Chrome and search YouTube…)"
              aria-label="Computer task"
            />
            <button type="submit" className="primary small" disabled={launching || !taskPrompt.trim()}>
              {launching ? <span className="spin" aria-hidden /> : <ArrowUp size={14} />}
              <span>Run on computer</span>
            </button>
          </div>
          {installedProviders.length > 0 && (
            <div className="computer-model-row small">
              <span className="muted">Team model</span>
              <SelectMenu
                ariaLabel="Computer agent provider"
                variant="pill"
                value={selectedProvider}
                icon={selectedProvider ? <ProviderLogo id={selectedProvider} size={13} /> : undefined}
                options={installedProviders.map((p) => {
                  const st = statusById.get(p.id);
                  const note =
                    st?.signed_in === true
                      ? st.account ? `Signed in · ${st.account}` : "Signed in"
                      : st?.signed_in === false
                        ? "Not signed in"
                        : undefined;
                  return { value: p.id, label: p.name, note };
                })}
                onChange={(val) => onProviderChange(val)}
              />
              {activeProvider && activeProvider.models.length > 0 && (
                <SelectMenu
                  ariaLabel="Computer agent model"
                  variant="pill"
                  value={selectedModel}
                  options={activeProvider.models.map((m) => ({
                    value: m.id,
                    label: m.name || m.id,
                    note: m.default ? "Default" : undefined,
                  }))}
                  onChange={(val) => setSelectedModel(val)}
                />
              )}
            </div>
          )}
        </form>

        {!inSandbox && (
          <div className="ask-ideas" aria-label="Computer task ideas">
            {QUICK_TASKS.map((t) => (
              <button key={t} type="button" className="idea" onClick={() => setTaskPrompt(t)}>
                {t}
              </button>
            ))}
          </div>
        )}

        {error && <div className="error-line small">{error}</div>}

        {activeSession?.handoff && (
          <form className="computer-handoff-banner" onSubmit={(e) => void resumeHandoff(e)}>
            <div className="row between">
              <div className="row gap">
                <Hand size={15} aria-hidden />
                <span className="strong">Human intervention required</span>
                <span className="computer-handoff-tag mono">{activeSession.handoff.category}</span>
              </div>
              <span className="small muted">Paused by {activeSession.handoff.agent_name}</span>
            </div>
            <div className="strong small">{activeSession.handoff.reason}</div>
            <p className="small muted" style={{ margin: 0 }}>
              {activeSession.handoff.instructions}
            </p>
            <div className="computer-handoff-actions">
              <input
                className="grow"
                value={handoffNote}
                onChange={(e) => setHandoffNote(e.target.value)}
                placeholder="Optional note after you complete it (e.g. Signed in)…"
              />
              <button type="submit" className="primary small" disabled={resuming}>
                <Play size={12} /> {resuming ? "Resuming…" : "Done"}
              </button>
            </div>
          </form>
        )}

        <div className={inSandbox ? "computer-sandbox-grid" : "computer-grid"}>
          <section className="computer-col computer-stage-col">
            <div className="row between">
              <h2 className="section-title">
                {inSandbox ? "Live sandbox screen" : "Live screen"}
              </h2>
              <button
                type="button"
                className="small"
                disabled={!caps?.enabled || capturing}
                onClick={() => void capture()}
              >
                <Camera size={12} /> {capturing ? "Capturing…" : "Capture screen"}
              </button>
            </div>
            {screen ? (
              <div className="computer-screen-wrap">
                <img
                  src={`data:${screen.mime};base64,${screen.data}`}
                  alt="Local desktop screen"
                  className="computer-screen-img"
                  title="Click anywhere on the image to click there on your screen"
                  onClick={(e) => void onScreenClick(e)}
                />
                <div className="small muted mono">{screen.info} · click image to click screen</div>
              </div>
            ) : (
              <p className="small muted">
                {caps?.enabled
                  ? "Click Capture screen to view your desktop and interact directly."
                  : "Enable Computer access above to capture the screen or control apps."}
              </p>
            )}

            <div className="computer-quick-block">
              <h2 className="section-title">Quick actions</h2>
              <form className="computer-inline-form" onSubmit={(e) => void searchYouTube(e)}>
                <input
                  className="grow"
                  value={ytQuery}
                  onChange={(e) => setYtQuery(e.target.value)}
                  placeholder="Search YouTube in Chrome…"
                  disabled={!caps?.enabled}
                />
                <button type="submit" className="small" disabled={!caps?.enabled || !ytQuery.trim()}>
                  <ExternalLink size={12} /> YouTube
                </button>
              </form>

              <form className="computer-inline-form" onSubmit={(e) => void openUrl(e)}>
                <input
                  className="grow mono"
                  value={urlInput}
                  onChange={(e) => setUrlInput(e.target.value)}
                  placeholder="https://…"
                  disabled={!caps?.enabled}
                />
                <button type="submit" className="small" disabled={!caps?.enabled || !urlInput.trim()}>
                  Open URL
                </button>
              </form>

              <div className="computer-apps">
                <span className="small muted">Switch app (Super):</span>
                {QUICK_APPS.map((app) => (
                  <button
                    key={app.id}
                    type="button"
                    className="ghost small"
                    disabled={!caps?.enabled}
                    onClick={() =>
                      void act(
                        { action: "switch_app", app: app.label.toLowerCase(), maximize: true },
                        `Switched to ${app.label}`,
                      )
                    }
                  >
                    {app.label}
                  </button>
                ))}
              </div>

              <div className="computer-apps">
                <span className="small muted">
                  <Keyboard size={11} aria-hidden style={{ marginRight: 4, verticalAlign: "-1px" }} />
                  OS keys:
                </span>
                {[
                  { label: "Win / Super", key: "Super" },
                  { label: "Alt+Tab", key: "Alt+Tab" },
                  { label: "Maximize", key: "Super+Up" },
                  { label: "Show Desktop", key: "Super+d" },
                ].map((k) => (
                  <button
                    key={k.key}
                    type="button"
                    className="ghost small"
                    disabled={!caps?.enabled}
                    onClick={() => void act({ action: "press", key: k.key }, `Pressed ${k.label}`)}
                  >
                    {k.label}
                  </button>
                ))}
              </div>

              <div className="computer-windows">
                <div className="row between">
                  <span className="small muted">
                    <AppWindow size={12} aria-hidden /> Open windows
                  </span>
                  <button type="button" className="ghost small" disabled={!caps?.enabled} onClick={() => void refreshWindows()}>
                    <RefreshCw size={12} /> Refresh
                  </button>
                </div>
                {windows.length > 0 && (
                  <ul className="computer-win-list small">
                    {windows.slice(0, 12).map((line, i) => {
                      const title = line.split(/\s+/).slice(3).join(" ") || line;
                      return (
                        <li key={i}>
                          <button
                            type="button"
                            className="link small clip"
                            onClick={() => void act({ action: "focus_window", title }, `Focused ${title}`)}
                          >
                            {title}
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                )}
              </div>
            </div>
          </section>

          <section className="computer-col computer-team-col" aria-label="Computer agent team">
            <div className="row between">
              <h2 className="section-title">
                <Users size={13} aria-hidden style={{ marginRight: 6, verticalAlign: "-2px" }} />
                Agent team
              </h2>
              {activeSession && (
                <span className={`computer-status computer-status-${activeSession.status}`}>
                  {activeSession.status === "running" && <span className="spin" aria-hidden />}
                  {activeSession.status.replace("_", " ")}
                </span>
              )}
            </div>

            {activeSession ? (
              <div className="computer-team-panel">
                <div className="strong small">{activeSession.task}</div>

                {activeSession.error && <div className="error-line small">{activeSession.error}</div>}

                {activeSession.final_reply && (
                  <div className="computer-final-reply">
                    <div className="small muted">Main Agent report</div>
                    <pre className="computer-reply-text">{activeSession.final_reply}</pre>
                  </div>
                )}

                <div className="computer-agents-list">
                  {activeSession.agents.map((agent) => (
                    <div key={agent.id} className="computer-agent-row">
                      <div className="row between">
                        <div className="row gap small">
                          <span className="strong">{agent.name}</span>
                          <span className="muted">{agent.role}</span>
                        </div>
                        <span className={`small computer-status computer-status-${agent.status}`}>
                          {agent.status === "working" && <span className="spin" aria-hidden />}
                          {agent.status.replace(/_/g, " ")}
                        </span>
                      </div>
                      {agent.id !== "main" && <div className="small muted">{agent.task}</div>}
                      {agent.activity.length > 0 && (
                        <div className="computer-agent-activity small muted mono">
                          {agent.activity.slice(-3).join("  ·  ")}
                        </div>
                      )}
                      {agent.id !== "main" && agent.report && (
                        <div className="computer-agent-report small">
                          <span className="muted">Reported back: </span>
                          <span>{agent.report}</span>
                        </div>
                      )}
                    </div>
                  ))}
                </div>

                {activeSession.steps && activeSession.steps.length > 0 && (
                  <div className="computer-steps-block">
                    <div className="small muted">Action timeline ({activeSession.steps.length})</div>
                    <ol className="computer-steps-list small mono">
                      {activeSession.steps.slice(-14).map((st) => (
                        <li key={st.seq}>
                          <span className="muted">{st.seq}.</span> <span>{st.summary}</span>
                        </li>
                      ))}
                    </ol>
                  </div>
                )}

                {!inSandbox && (
                  <form
                    className="computer-followup-form"
                    onSubmit={(e) => void runComputerTask(e, activeSession.id)}
                  >
                    <input
                      className="grow"
                      value={followUpPrompt}
                      onChange={(e) => setFollowUpPrompt(e.target.value)}
                      placeholder="Continue from this session (keeps full history)…"
                      aria-label="Follow-up computer task"
                    />
                    <button
                      type="submit"
                      className="small"
                      disabled={launching || !followUpPrompt.trim()}
                    >
                      <CornerDownRight size={12} /> Continue
                    </button>
                  </form>
                )}
              </div>
            ) : (
              <p className="small muted">
                Start a task above. The Main Agent coordinates desktop actions (Super/Windows app switching, OCR-grounded clicks, scrolling, and Human Intervention handoffs) and saves full step history here.
              </p>
            )}

            {sessions.length > 0 && (
              <div className="computer-history-panel">
                <div className="row between">
                  <span className="small muted">
                    <History size={12} aria-hidden style={{ marginRight: 5, verticalAlign: "-2px" }} />
                    Computer history ({sessions.length})
                  </span>
                  <button
                    type="button"
                    className="ghost small"
                    onClick={() => void clearHistory()}
                    title="Clear saved computer session history"
                  >
                    <Trash2 size={11} /> Clear
                  </button>
                </div>
                <ul className="computer-history-list small">
                  {sessions.slice(0, 12).map((s) => (
                    <li key={s.id} className={activeSession?.id === s.id ? "is-active" : ""}>
                      <button
                        type="button"
                        className="computer-history-item"
                        onClick={() => void api.getComputerSession(s.id).then(setActiveSession, () => {})}
                      >
                        <span className="clip">{s.task}</span>
                        <span className="mono muted">
                          {s.step_count} steps · {s.status.replace("_", " ")}
                        </span>
                      </button>
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </section>
        </div>
      </div>
    </div>
  );
}

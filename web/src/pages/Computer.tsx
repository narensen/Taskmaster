import { useEffect, useMemo, useRef, useState, type FormEvent, type MouseEvent } from "react";
import { AppWindow, ArrowUp, Camera, ExternalLink, Monitor, RefreshCw, Square, Users } from "lucide-react";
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
    // Prefer a signed-in provider when nothing has been picked yet (or if the initial default is signed out and a signed-in one just loaded).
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

  useEffect(() => {
    if (!activeSession || activeSession.status !== "running") return;
    const id = activeSession.id;
    const timer = window.setInterval(() => {
      void api.getComputerSession(id).then((next) => {
        setActiveSession(next);
        if (next.status !== "running") {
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

  const runComputerTask = async (e: FormEvent) => {
    e.preventDefault();
    const prompt = taskPrompt.trim();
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
      });
      setActiveSession(started);
      setTaskPrompt("");
      loadSessions();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLaunching(false);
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
    <div className="page computer-page" data-testid="computer-page">
      <header className="computer-head">
        <div className="row gap">
          <Monitor size={18} strokeWidth={1.75} aria-hidden />
          <h1>Computer</h1>
          <span className="muted small">Direct desktop, browser &amp; app control</span>
        </div>
        <label className="row gap small" style={{ cursor: "pointer" }}>
          <input
            type="checkbox"
            checked={Boolean(caps?.enabled)}
            disabled={toggling || !caps}
            onChange={(e) => void toggle(e.target.checked)}
          />
          <span className="strong">{caps?.enabled ? "Enabled" : "Disabled"}</span>
        </label>
      </header>

      {caps && (
        <div className="computer-backends small muted">
          <span>screen: <code className="mono">{caps.screenshot_backend ?? "missing"}</code></span>
          <span>cursor: <code className="mono">{caps.pointer_backend ?? "missing"}</code></span>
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

      <div className="ask-ideas" aria-label="Computer task ideas">
        {QUICK_TASKS.map((t) => (
          <button key={t} type="button" className="idea" onClick={() => setTaskPrompt(t)}>
            {t}
          </button>
        ))}
      </div>

      {error && <div className="error-line small">{error}</div>}

      {activeSession && (
        <section className="computer-team-panel" aria-label="Computer agent team">
          <div className="computer-team-head">
            <div className="row gap">
              <Users size={14} aria-hidden />
              <span className="strong">{activeSession.task}</span>
            </div>
            <div className="row gap small">
              <span className="mono muted">
                {activeSession.harness}
                {activeSession.model ? ` · ${activeSession.model}` : ""}
              </span>
              <span className={`computer-status computer-status-${activeSession.status}`}>
                {activeSession.status === "running" && <span className="spin" aria-hidden />}
                {activeSession.status}
              </span>
              {activeSession.status === "running" && (
                <button type="button" className="ghost small" onClick={() => void stopSession()}>
                  <Square size={11} /> Stop
                </button>
              )}
            </div>
          </div>

          {activeSession.error && (
            <div className="error-line small">{activeSession.error}</div>
          )}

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
                    <span className="mono muted">
                      {agent.harness}
                      {agent.model ? ` · ${agent.model}` : ""}
                    </span>
                  </div>
                  <span className={`small computer-status computer-status-${agent.status}`}>
                    {agent.status === "working" && <span className="spin" aria-hidden />}
                    {agent.status}
                  </span>
                </div>
                {agent.id !== "main" && (
                  <div className="small muted">{agent.task}</div>
                )}
                {agent.activity.length > 0 && (
                  <div className="computer-agent-activity small muted mono">
                    {agent.activity.slice(-3).join("  ·  ")}
                  </div>
                )}
                {agent.id !== "main" && agent.report && (
                  <div className="computer-agent-report small">
                    <span className="muted">Reported back to Main Agent: </span>
                    <span>{agent.report}</span>
                  </div>
                )}
              </div>
            ))}
          </div>

          {sessions.length > 1 && (
            <div className="computer-sessions-bar small">
              <span className="muted">Recent:</span>
              {sessions.slice(0, 6).map((s) => (
                <button
                  key={s.id}
                  type="button"
                  className={s.id === activeSession.id ? "link strong" : "link muted"}
                  onClick={() => void api.getComputerSession(s.id).then(setActiveSession, () => {})}
                >
                  {s.task.slice(0, 36)}
                  {s.task.length > 36 ? "…" : ""}
                </button>
              ))}
            </div>
          )}
        </section>
      )}

      <div className="computer-grid">
        <section className="computer-col">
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
            <span className="small muted">Launch app:</span>
            {QUICK_APPS.map((app) => (
              <button
                key={app.id}
                type="button"
                className="ghost small"
                disabled={!caps?.enabled}
                onClick={() => void act({ action: "open_app", app: app.id }, `Launched ${app.label}`)}
              >
                {app.label}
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
        </section>

        <section className="computer-col">
          <div className="row between">
            <h2 className="section-title">Live screen</h2>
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
        </section>
      </div>
    </div>
  );
}

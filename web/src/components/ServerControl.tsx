import { useCallback, useEffect, useRef, useState } from "react";
import { Check, ChevronDown, Copy, ExternalLink, Package, Play, RefreshCw, RotateCcw, Server, Square, Terminal, Wifi } from "lucide-react";
import { api, type ConnectView, type ServerView } from "../api";
import { navigate } from "../router";
import { toast } from "../overlay";
import { Tip } from "./Tip";

type ShipInfo = Awaited<ReturnType<typeof api.ship>>;

export function ServerButton({ startOpen = false }: { startOpen?: boolean }) {
  const [open, setOpen] = useState(startOpen);
  const [view, setView] = useState<ServerView | null>(null);
  const [connect, setConnect] = useState<ConnectView | null>(null);
  const [ship, setShip] = useState<ShipInfo | null>(null);
  const [shipOtp, setShipOtp] = useState("");
  const [confirmPubTarget, setConfirmPubTarget] = useState<string | null>(null);
  const [shipOut, setShipOut] = useState<{ label: string; ok: boolean; text: string } | null>(null);
  const [cmdInput, setCmdInput] = useState("");
  const [cmdEdited, setCmdEdited] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [showLogs, setShowLogs] = useState(false);
  const [actionOut, setActionOut] = useState<{ name: string; ok: boolean; text: string } | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const btn = useRef<HTMLButtonElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<{ right: number; top: number } | null>(null);

  const load = useCallback(
    async (withShip = false) => {
      try {
        const [sv, cv, sh] = await Promise.all([
          api.projectServer(),
          api.connect().catch(() => null),
          withShip ? api.ship().catch(() => null) : Promise.resolve(null),
        ]);
        setView(sv);
        if (cv) setConnect(cv);
        if (sh) setShip(sh);
        setError(null);
      if (!cmdEdited && sv.command && (sv.state === "running" || sv.state === "starting")) {
        setCmdInput(sv.command);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, [cmdEdited]);

  useEffect(() => {
    const timer = window.setTimeout(() => void load(), 0);
    const onOpenReq = () => setOpen(true);
    const onRefreshReq = () => void load();
    window.addEventListener("taskmaster-open-server", onOpenReq);
    window.addEventListener("taskmaster-server-changed", onRefreshReq);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("taskmaster-open-server", onOpenReq);
      window.removeEventListener("taskmaster-server-changed", onRefreshReq);
    };
  }, [load]);

  useEffect(() => {
    if (!open) return;
    void load(true);
    const position = () => {
      const rect = btn.current?.getBoundingClientRect();
      if (!rect) return;
      setPlace({
        right: Math.max(8, window.innerWidth - rect.right),
        top: Math.max(8, rect.bottom + 8),
      });
    };
    position();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    const onPointer = (e: MouseEvent) => {
      const target = e.target;
      if (!(target instanceof Node)) return;
      if (btn.current?.contains(target) || pop.current?.contains(target)) return;
      setOpen(false);
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("mousedown", onPointer);
    window.addEventListener("resize", position);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("mousedown", onPointer);
      window.removeEventListener("resize", position);
    };
  }, [open, load]);

  useEffect(() => {
    if (!open || view?.state !== "starting") return;
    const poll = window.setInterval(() => {
      if (document.visibilityState === "visible") void load();
    }, 1500);
    return () => window.clearInterval(poll);
  }, [open, view?.state, load]);

  const copyText = (key: string, text: string) => {
    void navigator.clipboard?.writeText(text).then(() => {
      setCopiedKey(key);
      window.setTimeout(() => setCopiedKey((cur) => (cur === key ? null : cur)), 1800);
    });
  };

  const launch = async (overrideCmd?: string) => {
    const command = (overrideCmd ?? cmdInput).trim();
    setBusy("start");
    setError(null);
    try {
      const next = await api.startProjectServer(command ? { command } : {});
      setView(next);
      window.dispatchEvent(new Event("taskmaster-server-changed"));
      toast(next.port ? `Server listening on :${next.port}` : "Starting project server");
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setError(msg);
      toast("Could not launch server", msg);
    } finally {
      setBusy(null);
    }
  };

  const restart = async () => {
    const command = cmdInput.trim();
    setBusy("restart");
    setError(null);
    try {
      const next = await api.restartProjectServer(command ? { command } : {});
      setView(next);
      window.dispatchEvent(new Event("taskmaster-server-changed"));
      toast("Restarted project server");
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setError(msg);
    } finally {
      setBusy(null);
    }
  };

  const stop = async () => {
    setBusy("stop");
    setError(null);
    try {
      const next = await api.stopProjectServer();
      setView(next);
      window.dispatchEvent(new Event("taskmaster-server-changed"));
      toast("Project server stopped");
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setError(msg);
    } finally {
      setBusy(null);
    }
  };

  const switchNetwork = async (mode: "local" | "lan" | "tailscale") => {
    setBusy(mode);
    setError(null);
    try {
      const next = await api.setConnectNetwork(mode);
      setConnect(next);
      toast(mode === "lan" ? "LAN access enabled" : mode === "tailscale" ? "Tailscale access enabled" : "Local-only access");
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setError(msg);
      toast("Network switch failed", msg);
    } finally {
      setBusy(null);
    }
  };

  const state = view?.state ?? "none";
  const running = state === "running";
  const starting = state === "starting";
  const active = running || starting;
  const openUrl = (() => {
    if (!view?.url) return null;
    const host = window.location.hostname;
    const isLocalClient = host === "127.0.0.1" || host === "localhost" || host === "::1";
    return !isLocalClient && view.proxy_url ? api.serverProxyUrl("/") : view.url;
  })();

  const netMode = connect?.network_mode ?? (connect?.only_this_computer ? "local" : "lan");
  const primaryRoute = connect?.routes?.find((r) => r.kind !== "this-computer") ?? connect?.routes?.[0];
  const actions = view?.actions ?? [];

  return (
    <div className="server-anchor">
      {open && place && (
        <div
          ref={pop}
          className="server-pop"
          role="dialog"
          aria-label="Project tools"
          data-testid="server-popover"
          style={place}
        >
          <div className="server-pop-head">
            <div className="server-pop-title">
              <Server size={13} strokeWidth={1.75} aria-hidden />
              <span>Project tools</span>
              <span className={`server-state-text st-${state}`}>
                {running && view?.port ? `:${view.port}` : starting ? "Starting" : state === "failed" ? "Failed" : "Stopped"}
              </span>
            </div>
            <button
              type="button"
              className="ghost small"
              onClick={() => void load()}
              aria-label="Refresh server status"
              title="Refresh"
            >
              <RefreshCw size={12} />
            </button>
          </div>

          <div className="server-section">
            <div className="server-cmd-row">
              <input
                type="text"
                className="server-cmd-input mono"
                value={cmdInput}
                onChange={(e) => {
                  setCmdEdited(true);
                  setCmdInput(e.target.value);
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !busy) {
                    e.preventDefault();
                    void launch();
                  }
                }}
                placeholder={view?.detected_command || "Auto-detect dev script or static files"}
                aria-label="Server command"
                data-testid="server-command-input"
              />
              {!active ? (
                <button
                  type="button"
                  className="primary small"
                  disabled={busy !== null}
                  onClick={() => void launch()}
                  data-testid="server-start-btn"
                >
                  <Play size={12} strokeWidth={2} aria-hidden />
                  <span>{busy === "start" ? "Starting…" : "Launch"}</span>
                </button>
              ) : (
                <button
                  type="button"
                  className="small"
                  disabled={busy !== null}
                  onClick={() => void stop()}
                  data-testid="server-stop-btn"
                >
                  <Square size={11} strokeWidth={2} aria-hidden />
                  <span>{busy === "stop" ? "Stopping…" : "Stop"}</span>
                </button>
              )}
            </div>

            {active && view?.url && (
              <div className="server-url-row" data-testid="server-live-url">
                <span className="server-url-text mono clip" title={view.url}>
                  {view.url}
                </span>
                <div className="server-url-actions">
                  {openUrl && (
                    <button
                      type="button"
                      className="small"
                      onClick={() => window.open(openUrl, "_blank", "noopener")}
                      title="Open in browser"
                      data-testid="server-open-btn"
                    >
                      <ExternalLink size={12} aria-hidden />
                      <span>Open</span>
                    </button>
                  )}
                  <button
                    type="button"
                    className="ghost small"
                    onClick={() => copyText("proj", view.url!)}
                    aria-label="Copy server URL"
                    title="Copy URL"
                  >
                    {copiedKey === "proj" ? <Check size={12} /> : <Copy size={12} />}
                  </button>
                  <button
                    type="button"
                    className="ghost small"
                    disabled={busy !== null}
                    onClick={() => void restart()}
                    aria-label="Restart server"
                    title="Restart server"
                    data-testid="server-restart-btn"
                  >
                    <RotateCcw size={12} />
                  </button>
                </div>
              </div>
            )}

            {(view?.reason || error) && (
              <div className="server-error small">{error || view?.reason}</div>
            )}

            {(active || !!view?.output) && (
              <div className="server-logs-wrap">
                <button
                  type="button"
                  className="ghost small server-logs-toggle"
                  onClick={() => setShowLogs((v) => !v)}
                  aria-expanded={showLogs}
                >
                  <Terminal size={12} aria-hidden />
                  <span>{showLogs ? "Hide server logs" : "View server logs"}</span>
                </button>
                {showLogs && (
                  <pre className="server-logs-pre mono" data-testid="server-logs-pre">
                    {view?.output?.trim() || "Waiting for output…"}
                  </pre>
                )}
              </div>
            )}
          </div>

          {(actions.length > 0 || view?.t3_json_available) && (
            <div className="server-section">
              <div className="server-section-head">
                <span className="small muted">Project scripts</span>
                {view?.t3_json_available && actions.length === 0 && (
                  <button
                    type="button"
                    className="ghost small"
                    onClick={() => {
                      void api.importT3Actions().then(() => void load(), (err) => setError(String(err)));
                    }}
                  >
                    Import t3.json
                  </button>
                )}
              </div>
              {actions.length > 0 && (
                <div className="server-scripts-list">
                  {actions.map((act) => (
                    <div key={act.id} className="server-script-row">
                      <span className="small clip" title={act.command}>
                        {act.name}
                      </span>
                      <div className="row gap">
                        <button
                          type="button"
                          className="ghost small"
                          disabled={busy !== null}
                          onClick={() => {
                            setCmdEdited(true);
                            setCmdInput(act.command);
                            void launch(act.command);
                          }}
                          title={`Launch "${act.command}" as background server`}
                        >
                          Server
                        </button>
                        <button
                          type="button"
                          className="small"
                          disabled={busy !== null}
                          onClick={() => {
                            setBusy(`action:${act.id}`);
                            void api
                              .runProjectAction(act.id)
                              .then((res) => {
                                setActionOut({
                                  name: act.name,
                                  ok: res.ok,
                                  text: (res.stdout || res.stderr || "(no output)").trim(),
                                });
                              })
                              .catch((err) => setError(err instanceof Error ? err.message : String(err)))
                              .finally(() => setBusy(null));
                          }}
                        >
                          {busy === `action:${act.id}` ? "Running…" : "Run"}
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              )}
              {actionOut && (
                <pre className="server-logs-pre mono">
                  {`${actionOut.name} (${actionOut.ok ? "ok" : "failed"})\n${actionOut.text}`}
                </pre>
              )}
            </div>
          )}

          {connect && (
            <details className="server-section server-disclosure">
              <summary className="server-section-head server-disclosure-summary">
                <span className="small muted server-studio-label">
                  <Wifi size={12} aria-hidden /> Network reach
                </span>
                <span className="small muted">
                  {connect.only_this_computer ? "Local only" : netMode === "tailscale" ? "Tailscale" : "LAN"}
                </span>
              </summary>
              <div className="server-disclosure-body">
                {primaryRoute && (
                  <div className="server-url-row">
                    <span className="server-url-text mono clip" title={primaryRoute.url}>
                      {primaryRoute.address}
                    </span>
                    <div className="server-url-actions">
                      <button
                        type="button"
                        className="ghost small"
                        onClick={() => copyText("studio", primaryRoute.url)}
                        aria-label="Copy Taskmaster URL"
                        title="Copy URL"
                      >
                        {copiedKey === "studio" ? <Check size={12} /> : <Copy size={12} />}
                      </button>
                      <button
                        type="button"
                        className="ghost small"
                        onClick={() => window.open(primaryRoute.url, "_blank", "noopener")}
                        title="Open in new browser tab"
                      >
                        <ExternalLink size={12} />
                      </button>
                    </div>
                  </div>
                )}
                {netMode !== "all" && (
                  <div className="server-net-row" role="group" aria-label="Network exposure">
                    <button
                      type="button"
                      className={`small ${connect.only_this_computer ? "primary" : "ghost"}`}
                      disabled={busy !== null || connect.can_disconnect === false}
                      onClick={() => void switchNetwork("local")}
                    >
                      Local only
                    </button>
                    <button
                      type="button"
                      className={`small ${netMode === "lan" ? "primary" : "ghost"}`}
                      disabled={busy !== null}
                      onClick={() => void switchNetwork("lan")}
                    >
                      {busy === "lan" ? "Opening…" : "LAN"}
                    </button>
                    <button
                      type="button"
                      className={`small ${netMode === "tailscale" ? "primary" : "ghost"}`}
                      disabled={busy !== null}
                      onClick={() => void switchNetwork("tailscale")}
                    >
                      {busy === "tailscale" ? "Opening…" : "Tailscale"}
                    </button>
                  </div>
                )}
                <button
                  type="button"
                  className="ghost small"
                  onClick={() => {
                    setOpen(false);
                    navigate("/connect");
                  }}
                >
                  Open Devices &amp; QR →
                </button>
              </div>
            </details>
          )}

          {ship && (
            <details open className="server-section server-disclosure" data-testid="ship-section">
              <summary className="server-section-head server-disclosure-summary">
                <span className="small muted server-studio-label">
                  <Package size={12} aria-hidden /> Release
                </span>
                <span className="small muted mono">
                  {ship.git.clean ? `${ship.git.branch || "clean"} · clean` : `${ship.git.dirty_count} uncommitted`}
                </span>
              </summary>
              <div className="server-disclosure-body">
              {ship.targets.length === 0 ? (
                <div className="muted small">No npm, Cargo, PyPI, or Docker manifest detected in this project.</div>
              ) : (
                <div className="server-actions-list">
                  {ship.targets.map((t) => (
                  <div key={t.id} className="server-action-row">
                    <div className="server-ship-meta">
                      <span className="small clip">
                        <strong>{t.name}</strong>
                        {t.version ? <span className="mono muted"> v{t.version}</span> : null}
                      </span>
                      <span className="muted mono" style={{ fontSize: "10px" }}>
                        {t.ecosystem}
                        {t.private ? " · private" : ""}
                      </span>
                    </div>
                    {!t.private && (
                      <div className="row gap">
                        <button
                          type="button"
                          className="ghost small"
                          disabled={busy !== null}
                          onClick={() => {
                            setBusy(`dry:${t.id}`);
                            setConfirmPubTarget(null);
                            void api
                              .shipDryRun(t.id)
                              .then((res) => {
                                setShipOut({
                                  label: `${t.id} dry-run (${res.ok ? "ok" : "failed"})`,
                                  ok: res.ok,
                                  text: res.output || "(no output)",
                                });
                              })
                              .catch((err) => setError(err instanceof Error ? err.message : String(err)))
                              .finally(() => setBusy(null));
                          }}
                        >
                          {busy === `dry:${t.id}` ? "Checking…" : "Dry-run"}
                        </button>
                        {confirmPubTarget === t.id ? (
                          <button
                            type="button"
                            className="primary small"
                            disabled={busy !== null}
                            onClick={() => {
                              setBusy(`pub:${t.id}`);
                              setConfirmPubTarget(null);
                              void api
                                .shipPublish(t.id, shipOtp.trim() || undefined, false)
                                .then((res) => {
                                  setShipOtp("");
                                  setShipOut({
                                    label: `${t.id} publish (${res.ok ? "published" : "failed"})`,
                                    ok: res.ok,
                                    text: res.output || "(done)",
                                  });
                                  toast(res.ok ? `Published ${t.name}` : `Publish failed for ${t.name}`);
                                })
                                .catch((err) => setError(err instanceof Error ? err.message : String(err)))
                                .finally(() => setBusy(null));
                            }}
                          >
                            Confirm
                          </button>
                        ) : (
                          <button
                            type="button"
                            className="small"
                            disabled={busy !== null}
                            onClick={() => setConfirmPubTarget(t.id)}
                          >
                            Publish
                          </button>
                        )}
                      </div>
                    )}
                  </div>
                  ))}
                </div>
              )}
              {confirmPubTarget && (
                <div className="row gap wrap" style={{ marginTop: 6 }}>
                  <input
                    type="password"
                    className="small grow mono"
                    value={shipOtp}
                    onChange={(e) => setShipOtp(e.target.value)}
                    placeholder="Optional 2FA / OTP code"
                    aria-label="Publish OTP"
                  />
                  <button type="button" className="ghost small" onClick={() => setConfirmPubTarget(null)}>
                    Cancel
                  </button>
                </div>
              )}
              {shipOut && (
                <pre className="server-logs-pre mono">
                  {`${shipOut.label}\n${shipOut.text}`}
                </pre>
              )}
              </div>
            </details>
          )}
        </div>
      )}
      <Tip label="Project tools" side="bottom">
        <button
          ref={btn}
          type="button"
          className={`tb-btn tb-server-btn ${active ? "is-active" : ""} ${open ? "on" : ""}`}
          aria-label={running && view?.port ? `Server running on port ${view.port}` : "Project tools"}
          aria-expanded={open}
          data-testid="launch-server-btn"
          onClick={() => setOpen((v) => !v)}
        >
          {active ? (
            <span className={`server-trigger-dot st-${state}`} aria-hidden />
          ) : (
            <Play size={12} strokeWidth={2} aria-hidden />
          )}
          <span className="tb-server-label">
            {running && view?.port ? `Server :${view.port}` : starting ? "Starting…" : "Project tools"}
          </span>
          <ChevronDown size={11} className="prov-chev" aria-hidden />
        </button>
      </Tip>
    </div>
  );
}

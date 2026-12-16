// Embedded live Virtual Desktop monitor and Computer/CDP tool feed inside RunView.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ExternalLink, Maximize2, Minimize2, Monitor, Pause, Play, RefreshCw } from "lucide-react";
import { api, type ComputerCapabilities } from "../api";
import { Link } from "../router";
import { isComputerOrBrowserTool, toolHeadline, type Surface, type ToolItem } from "./model";

interface ComputerStepRow {
  key: string;
  agent: string;
  item: ToolItem;
}

export function RunComputerPanel({
  active,
  surfaces,
}: {
  active: boolean;
  surfaces: Surface[];
}) {
  const [caps, setCaps] = useState<ComputerCapabilities | null>(null);
  const [screen, setScreen] = useState<{ mime: string; data: string; info: string } | null>(null);
  const [live, setLive] = useState(true);
  const [busy, setBusy] = useState(false);
  const [fullscreen, setFullscreen] = useState(false);
  const [statusNote, setStatusNote] = useState<string | null>(null);
  const lastHash = useRef<string | undefined>(undefined);

  useEffect(() => {
    if (!fullscreen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setFullscreen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [fullscreen]);

  const steps = useMemo<ComputerStepRow[]>(() => {
    const out: ComputerStepRow[] = [];
    for (const s of surfaces) {
      for (let ci = 0; ci < s.calls.length; ci++) {
        const call = s.calls[ci]!;
        for (let ii = 0; ii < call.items.length; ii++) {
          const item = call.items[ii]!;
          if (item.t === "tool" && isComputerOrBrowserTool(item.name)) {
            out.push({ key: `${s.id}:${ci}:${ii}`, agent: s.title || s.id, item });
          }
        }
      }
    }
    return out.reverse();
  }, [surfaces]);

  const captureOnce = useCallback(async () => {
    if (busy) return;
    setBusy(true);
    try {
      const res = await api.computerScreen({ compact: true, since_hash: lastHash.current });
      if (res.hash) lastHash.current = res.hash;
      if (!res.unchanged && res.data) {
        setScreen({ mime: res.mime, data: res.data, info: res.info });
      } else if (res.info) {
        setScreen((prev) => (prev ? { ...prev, info: res.info } : prev));
      }
      setStatusNote(null);
    } catch (err) {
      setStatusNote(err instanceof Error ? err.message : "Screen capture unavailable");
    } finally {
      setBusy(false);
    }
  }, [busy]);

  useEffect(() => {
    let alive = true;
    const check = () => {
      if (document.visibilityState !== "visible") return;
      api
        .computerStatus()
        .then((next) => {
          if (alive) setCaps(next);
        })
        .catch(() => {});
    };
    check();
    if (!active) return () => { alive = false; };
    const t = window.setInterval(check, 5000);
    return () => {
      alive = false;
      window.clearInterval(t);
    };
  }, [active]);

  const virtualRunning = Boolean(caps?.virtual_desktop?.running);
  // Live polling captures on a timer. That is fine for the virtual display (nothing
  // on the person's screen moves). Polling the host display is a screenshot every
  // couple of seconds, with the desktop's flash and shutter. Host frames come from
  // the agent's own captures, or from the refresh button.
  const canCapture = virtualRunning;

  useEffect(() => {
    if (!live || !canCapture) return;
    let inFlight = false;
    const poll = () => {
      if (inFlight || document.hidden) return;
      inFlight = true;
      api
        .computerScreen({ compact: true, since_hash: lastHash.current })
        .then((res) => {
          if (res.hash) lastHash.current = res.hash;
          if (!res.unchanged && res.data) {
            setScreen({ mime: res.mime, data: res.data, info: res.info });
          } else if (res.info) {
            setScreen((prev) => (prev ? { ...prev, info: res.info } : prev));
          }
          setStatusNote(null);
        })
        .catch(() => {})
        .finally(() => {
          inFlight = false;
        });
    };
    poll();
    const timer = window.setInterval(poll, active ? 1500 : 4000);
    return () => window.clearInterval(timer);
  }, [live, canCapture, active]);

  return (
    <div className="rcp-wrap" data-testid="run-computer-panel">
      <div className="rcp-head">
        <div className="rcp-title">
          <Monitor size={13} aria-hidden />
          <span>{virtualRunning ? `Virtual Desktop (${caps?.virtual_desktop.display ?? "Xvfb"})` : "Computer & Browser"}</span>
        </div>
        <div className="rcp-actions">
          <button
            type="button"
            className="ghost small"
            onClick={() => setLive((v) => !v)}
            title={live ? "Pause live refresh" : "Resume live refresh"}
          >
            {live ? <Pause size={12} aria-hidden /> : <Play size={12} aria-hidden />}
            <span>{live ? "Live" : "Paused"}</span>
          </button>
          <button
            type="button"
            className="ghost small"
            disabled={busy || !canCapture}
            onClick={() => void captureOnce()}
            title="Refresh screen now"
          >
            <RefreshCw size={12} aria-hidden />
          </button>
          <button
            type="button"
            className="ghost small"
            disabled={!screen}
            onClick={() => setFullscreen(true)}
            title="View Virtual Desktop in full screen"
            data-testid="run-computer-fullscreen"
          >
            <Maximize2 size={12} aria-hidden />
            <span>Full screen</span>
          </button>
          <Link to="/bots?bot=taskmaster-pa" className="button ghost small">
            <span>Open Bot</span>
            <ExternalLink size={11} aria-hidden />
          </Link>
        </div>
      </div>

      <div className="rcp-screen">
        {screen ? (
          <img
            src={`data:${screen.mime};base64,${screen.data}`}
            alt="Live desktop view for this run"
            className="rcp-img"
            decoding="sync"
            draggable={false}
            onDoubleClick={() => setFullscreen(true)}
            title="Double-click for full screen"
          />
        ) : (
          <div className="rcp-empty muted small">
            {statusNote
              ? statusNote
              : canCapture
                ? "Waiting for first screen frame…"
                : "Virtual Desktop boots automatically when an agent opens browser tabs or uses Computer tools."}
          </div>
        )}
        {screen?.info && <div className="rcp-caption mono small muted">{screen.info}</div>}
      </div>

      {fullscreen && screen && (
        <div className="comp-fullscreen-backdrop" role="dialog" aria-label="Full screen virtual desktop preview">
          <div className="comp-fullscreen-bar">
            <div className="row gap small">
              <Monitor size={14} aria-hidden />
              <span className="strong">
                {virtualRunning ? `Virtual Desktop (${caps?.virtual_desktop.display ?? "Xvfb"})` : "Computer & Browser"}
              </span>
              {screen.info && <span className="mono muted clip">{screen.info}</span>}
            </div>
            <div className="row gap small">
              <button
                type="button"
                className="ghost small"
                onClick={() => setLive((v) => !v)}
              >
                {live ? <Pause size={12} aria-hidden /> : <Play size={12} aria-hidden />}
                <span>{live ? "Live" : "Paused"}</span>
              </button>
              <button
                type="button"
                className="ghost small"
                disabled={busy || !canCapture}
                onClick={() => void captureOnce()}
              >
                <RefreshCw size={12} aria-hidden />
                <span>Refresh</span>
              </button>
              <button
                type="button"
                className="small"
                onClick={() => setFullscreen(false)}
              >
                <Minimize2 size={12} aria-hidden />
                <span>Exit full screen</span>
              </button>
            </div>
          </div>
          <div className="comp-fullscreen-stage">
            <img
              src={`data:${screen.mime};base64,${screen.data}`}
              alt="Full screen virtual desktop preview"
              decoding="sync"
              draggable={false}
            />
          </div>
        </div>
      )}

      <div className="rcp-feed">
        <div className="rcp-feed-head small muted">
          Computer &amp; Browser actions ({steps.length})
        </div>
        {steps.length === 0 ? (
          <p className="small muted rcp-feed-empty">No Computer or Virtual Chrome steps yet in this turn.</p>
        ) : (
          <ul className="rcp-list">
            {steps.slice(0, 40).map((row) => (
              <li key={row.key} className="rcp-row">
                <span className="rcp-agent">{row.agent.replace(/^Worker · /, "")}</span>
                <span className="rcp-label">{toolHeadline(row.item)}</span>
                {row.item.allowed === false && <span className="rcp-denied">denied</span>}
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}

import { useCallback, useEffect, useRef, useState } from "react";
import { desktopPoint } from "../../mobile/src/desktopPreview";
import type { ComputerSessionSummary } from "../../mobile/src/types";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { STALE_FRAME_NOTICE, freshFrameEligible, handoffReturnAction, handoffView, shouldResetHandoffInput } from "../../mobile/src/handoff";
import type { Act } from "./model";

type Shot = { mime: string; data?: string | null };
/** A picture the browser can let go of. A data: address is kept in memory for as long as the viewer is open. */
function pictureUrl({ mime, data }: Shot) {
  const raw = atob(data ?? "");
  const bytes = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
  return URL.createObjectURL(new Blob([bytes], { type: mime }));
}

export function DesktopWatch({ client, close, session, running, online, act, busy }: {
  client: TaskmasterClient; close: () => void; session?: ComputerSessionSummary; running: boolean; online: boolean; act: Act; busy: boolean;
}) {
  const view = handoffView(session);
  const active = view && !view.secret ? view : undefined;
  const scope = active?.scope ?? "";
  const canReturn = Boolean(active?.canReturn);
  const [dexter, setDexter] = useState("Checking Dexter…");
  const [armed, setArmed] = useState(false);
  const [pending, setPending] = useState(false);
  const [typed, setTyped] = useState("");
  const previousScope = useRef(scope);
  useEffect(() => {
    if (shouldResetHandoffInput(previousScope.current, scope)) {
      setArmed(false);
      setTyped("");
    }
    previousScope.current = scope;
  }, [scope]);
  useEffect(() => {
    if (!running) setPending(false);
    if (!pending) return;
    const timer = window.setTimeout(() => setPending(false), 60000);
    return () => clearTimeout(timer);
  }, [pending, running]);
  const received = useRef(0);
  const frameScope = useRef("");
  const [direct, setDirect] = useState(false);
  const [fast, setFast] = useState(false);
  const streaming = fast && !active;
  useEffect(() => {
    let active = true;
    void client.getDexterStatus().then(status => {
      if (active) setDexter(!status ? "Dexter unavailable" : status.running ? "Dexter running" :
        status.installed ? "Dexter installed · idle" : "Dexter not installed");
    });
    return () => { active = false; };
  }, [client]);
  const [frame, setFrame] = useState("");
  const [error, setError] = useState("");
  const frameRef = useRef("");
  const frameRaf = useRef(0);
  const latest = useRef<Shot | null>(null);
  const made = useRef(new Set<string>());
  /** Lets go of every picture but the ones named. */
  const release = useCallback((...keep: string[]) => {
    for (const url of made.current) {
      if (keep.includes(url)) continue;
      URL.revokeObjectURL(url);
      made.current.delete(url);
    }
  }, []);
  useEffect(() => () => release(), [release]);
  const showFrame = useCallback((shot: Shot) => {
    // Of several that arrive between two frames only the last is unpacked.
    latest.current = shot;
    // The picture on screen is no longer the newest, so a click on it does not count.
    frameRef.current = "";
    if (frameRaf.current) return;
    frameRaf.current = requestAnimationFrame(() => {
      frameRaf.current = 0;
      if (!latest.current) return;
      const uri = pictureUrl(latest.current);
      latest.current = null;
      made.current.add(uri);
      frameRef.current = uri;
      setFrame(uri);
    });
  }, []);
  useEffect(() => {
    let stopped = false;
    let timer: number;
    let stream: { close(): void } | undefined;
    let screenHash: string | undefined;
    received.current = 0;
    frameScope.current = "";
    setError("");
    setFrame("");
    frameRef.current = "";
    if (frameRaf.current) {
      cancelAnimationFrame(frameRaf.current);
      frameRaf.current = 0;
    }
    function stop() {
      stopped = true;
      stream?.close();
      clearTimeout(timer);
      if (frameRaf.current) {
        cancelAnimationFrame(frameRaf.current);
        frameRaf.current = 0;
      }
      close();
    }
    function visibility() {
      if (document.hidden) stop();
    }
    // Visible viewers × 0.5 requests/sec outside direct streaming.
    // Schedule after completion to keep one request in flight per viewer.
    async function refresh() {
      try {
        const requested = Date.now();
        const shot = await client.captureComputerScreen("desktop", screenHash);
        if (stopped) return;
        if (shot.stale || shot.source === "chrome") throw Error(STALE_FRAME_NOTICE);
        setDirect(shot.direct === true);
        if (shot.unchanged && screenHash && (!shot.hash || shot.hash === screenHash)) {
          // The host confirmed the displayed frame is still current; keep it.
          received.current = requested;
          frameScope.current = scope;
        } else if (shot.data && /^image\/(jpeg|png|webp)$/.test(shot.mime)) {
          received.current = requested;
          frameScope.current = scope;
          screenHash = shot.hash || undefined;
          showFrame(shot);
        } else {
          throw Error("No desktop image. Check screen capture permissions on the computer.");
        }
        setError("");
        timer = window.setTimeout(refresh, 2000);
      } catch (e) {
        if (!stopped) {
          screenHash = undefined;
          setArmed(false);
          setFrame("");
          latest.current = null;
          frameRef.current = "";
          received.current = 0;
          frameScope.current = "";
          setError(e instanceof Error ? e.message : "Desktop unavailable.");
          timer = window.setTimeout(refresh, 5000);
        }
      }
    }
    document.addEventListener("visibilitychange", visibility);
    window.addEventListener("pagehide", stop);
    if (streaming) {
      stream = client.subscribeDesktop(shot => {
        if (!stopped) {
          received.current = Date.now();
          frameScope.current = scope;
          showFrame(shot);
        }
      }, () => { if (!stopped) setFast(false); });
    } else {
      void refresh();
    }
    return () => {
      stopped = true;
      stream?.close();
      clearTimeout(timer);
      if (frameRaf.current) {
        cancelAnimationFrame(frameRaf.current);
        frameRaf.current = 0;
      }
      document.removeEventListener("visibilitychange", visibility);
      window.removeEventListener("pagehide", stop);
    };
  }, [client, close, streaming, scope, showFrame]);
  function input(x: number, y: number, control?: string) {
    if (!session || !active || busy) return;
    const action = active;
    const text = typed;
    setArmed(false);
    void act(async () => {
      if (!freshFrameEligible({
        session,
        handoffId: action.id,
        frameScope: frameScope.current,
        receivedAt: received.current,
        now: Date.now(),
        online,
        busy,
      })) throw Error(STALE_FRAME_NOTICE);
      const id = Array.from(crypto.getRandomValues(new Uint8Array(16)), b => b.toString(16).padStart(2, "0")).join("");
      if (control === "type") {
        await client.typeDuringHandoff(action.sessionId, action.id, id, text);
        setTyped("");
      } else {
        await client.clickDuringHandoff(action.sessionId, action.id, id, x, y, control);
      }
    }, control ? "Control sent" : "Desktop clicked");
  }
  const status = error ? "Viewing stopped" : streaming ? "Desktop · Streaming" : frame ? "Desktop · Auto-refresh" : "Connecting to desktop…";
  return <aside className="cloud-screen" aria-label="Computer desktop viewer">
    <div><span role="status">{status}</span>
      <button type="button" className="cloud-ghost" onClick={close}>Close screen</button>
    </div>
    {direct && !error && !active && <label><input type="checkbox" checked={fast}
      onChange={e => setFast(e.target.checked)} />
      Live stream · direct only</label>}
    {error && <p role="alert">{error}</p>}
    {frame && <img alt="Computer desktop" src={frame} decoding="async" onLoad={(e) => release(e.currentTarget.currentSrc, frameRef.current)} draggable={false} style={{cursor: armed ? "crosshair" : "default"}}
      onClick={event => {
        if (!armed || !active || !session || busy) return;
        const img = event.currentTarget;
        const rect = img.getBoundingClientRect();
        if (!img.complete || img.currentSrc !== frameRef.current) return;
        const point = desktopPoint(rect, { width: img.naturalWidth, height: img.naturalHeight },
          event.clientX - rect.left, event.clientY - rect.top);
        if (point) input(point.x, point.y);
      }} />}
    <div><small>{dexter}</small>
      {active && frame && <button type="button" className="cloud-ghost" disabled={busy} aria-pressed={armed}
        onClick={() => setArmed(!armed)}>{armed ? "Tap desktop once · Cancel" : "Send one click"}</button>}
    </div>
    {running && session && frame && <>
      <button type="button" className="cloud-chip" disabled={busy} onClick={() =>
        void act(() => client.requestDesktopControl(session.id, !pending), pending ? "Request cancelled" : "Control requested")
          .then(ok => { if (ok) setPending(!pending); })}>
        {pending ? "Cancel request" : "Request control"}
      </button>
      {pending && <small> Waiting up to 60 seconds for the next desktop action.</small>}
    </>}
    {canReturn && active && frame && <div className="cloud-actions" role="group" aria-label="Desktop keys">
      {(["up", "down", "Tab", "Escape", "BackSpace", "Return"] as const).map(key =>
        <button type="button" className="cloud-chip" key={key} disabled={busy} onClick={() => input(0, 0, key)}>
          {key === "up" ? "Scroll up" : key === "down" ? "Scroll down" : key}
        </button>)}
    </div>}
    {direct && canReturn && active && frame && <form className="cloud-inline-reply"
      onSubmit={e => { e.preventDefault(); if (typed) input(0, 0, "type"); }}>
      <input aria-label="Type on computer" placeholder="Text only · no passwords" value={typed}
        disabled={busy} autoComplete="off" maxLength={256} onChange={e => setTyped(e.target.value)} />
      <button type="submit" className="cloud-chip" disabled={busy || !typed}>Type</button>
    </form>}
    {canReturn && active && session && <button type="button" className="cloud-chip" disabled={busy}
      onClick={() => {
        const action = handoffReturnAction(session);
        if (action) void act(() => client.resumeComputerSession(action.sessionId, action.note, action.handoffId), "Control returned");
      }}>
      Return control to bot
    </button>}
  </aside>;
}

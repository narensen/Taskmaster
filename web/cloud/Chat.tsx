import { desktopPoint } from "../../mobile/src/desktopPreview";
import { host, native } from "./embedded";
import { Activity, ChevronDown, ArrowLeft, ArrowUp, Monitor, Square, SquarePen } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { BotAside, BotMessageRow, BotProvider, ComputerSessionSummary } from "../../mobile/src/types";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import {
  SECRET_HANDOFF_NOTICE,
  STALE_FRAME_NOTICE,
  freshFrameEligible,
  handoffOptionAction,
  handoffReplyAction,
  handoffReturnAction,
  handoffView,
  shouldResetHandoffInput,
  type HandoffAction,
} from "../../mobile/src/handoff";
import { Avatar, type Portrait } from "./Directory";
import { statusWord } from "./model";

type Act = (fn: () => Promise<unknown>, success: string) => Promise<boolean>;

const time = (ts: number) =>
  new Date(ts * (ts < 1e12 ? 1000 : 1)).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });

function Handoff({ s, act, client, disabled }: { s: ComputerSessionSummary; act: Act; client: TaskmasterClient; disabled: boolean }) {
  const view = handoffView(s);
  const scope = view?.scope ?? "";
  const previousScope = useRef(scope);
  const [reply, setReply] = useState("");
  const [sending, setSending] = useState(false);
  useEffect(() => {
    if (shouldResetHandoffInput(previousScope.current, scope)) {
      setReply("");
      setSending(false);
    }
    previousScope.current = scope;
  }, [scope]);
  if (!view) return null;
  const inactive = disabled || sending;
  async function run(action: HandoffAction | null, success: string, clearReply = false) {
    if (!action || inactive) return;
    setSending(true);
    try {
      const ok = await act(
        () => client.resumeComputerSession(action.sessionId, action.note, action.handoffId),
        success,
      );
      if (ok && clearReply) setReply("");
    } finally {
      setSending(false);
    }
  }
  return (
    <div className="cloud-handoff" role="group" aria-label={"Needs your help: " + (view.reason || "waiting")}>
      <strong>{view.reason}</strong>
      {view.instructions && <p>{view.instructions}</p>}
      {view.secret ? (
        <p className="cloud-muted cloud-secret-notice" role="note">{SECRET_HANDOFF_NOTICE}</p>
      ) : view.canReturn ? (
        <div className="cloud-actions">
          <button
            type="button"
            className="cloud-chip"
            disabled={inactive}
            onClick={() => void run(handoffReturnAction(s), "Control returned")}
          >
            Return control to bot
          </button>
        </div>
      ) : view.options.length > 0 ? (
        <div className="cloud-actions" role="group" aria-label="Choices">
          {view.options.map((option) => (
            <button
              type="button"
              key={option}
              className="cloud-chip"
              disabled={inactive}
              onClick={() => void run(handoffOptionAction(s, option), "Reply sent")}
            >
              {option}
            </button>
          ))}
        </div>
      ) : view.canReply ? (
        <form
          className="cloud-inline-reply"
          onSubmit={(e) => {
            e.preventDefault();
            const action = handoffReplyAction(s, reply);
            if (action) void run(action, "Reply sent", true);
          }}
        >
          <input
            aria-label="Reply"
            placeholder="Reply"
            value={reply}
            disabled={inactive}
            autoComplete="off"
            maxLength={4000}
            onChange={(e) => setReply(e.target.value)}
          />
          <button type="submit" className="cloud-send" disabled={inactive || !reply.trim()} aria-label="Send reply">
            <ArrowUp size={18} />
          </button>
        </form>
      ) : null}
    </div>
  );
}

// One subscription per open chat. A partial reply only invalidates its own
// turn, even when the command acknowledgement arrives after the first words.
function replyStore() {
  const rows = new Map<string, BotMessageRow>();
  const listeners = new Map<string, () => void>();
  return {
    receive(row: BotMessageRow) {
      if (row.role !== "assistant" || row.message_key !== row.session_id + ":reply") return;
      const prev = rows.get(row.session_id);
      if (prev && prev.via !== "local-stream" && row.via === "local-stream") return;
      if (rows.size >= 32 && !prev) rows.delete(rows.keys().next().value!);
      rows.set(row.session_id, row);
      listeners.get(row.session_id)?.();
    },
    subscribe(id: string, notify: () => void) {
      listeners.set(id, notify);
      return () => { listeners.delete(id); };
    },
    read: (id: string) => rows.get(id),
  };
}

function Turn({
  replies,
  s,
  act,
  client,
  disabled,
}: {
  replies: ReturnType<typeof replyStore>;
  s: ComputerSessionSummary;
  act: Act;
  client: TaskmasterClient;
  disabled: boolean;
}) {
  const [checking, setChecking] = useState(false);
  const [answer, setAnswer] = useState<BotAside>();
  const [error, setError] = useState("");
  const updateRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (answer) updateRef.current?.scrollIntoView({ block: "nearest" });
  }, [answer]);
  const saved = s.job?.asides?.at(-1);
  const update = answer && (!saved || answer.ts >= saved.ts) ? answer : saved;
  async function checkProgress() {
    if (checking) return;
    setChecking(true);
    setError("");
    try {
      const result = await client.askComputerSession(s.id, "How is it going?", false);
      setAnswer(result.aside);
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not check progress.");
    } finally {
      setChecking(false);
    }
  }
  const steps = s.job?.milestones ?? [];
  const row = useSyncExternalStore(notify => replies.subscribe(s.id, notify), () => replies.read(s.id));
  const preview = s.status === "running" && !s.final_reply ? row : undefined;
  const live = s.status === "running" && (!preview || preview.via === "local-stream");
  const local = preview?.via === "local-stream" || s.model?.startsWith("ollama/");
  const view = handoffView(s);
  return (
    <article className="cloud-turn" data-status={s.status}>
      <p className="cloud-msg-user">{s.task}</p>
      <div className="cloud-msg-bot">
        <div className="cloud-author">
          <strong>{s.bot_name || "Assistant"}</strong>
          <time>{time(s.created_at)}</time>
          {local ? <span>Local · {s.model?.startsWith("ollama/") ? s.model.slice(7) : "Ollama"}</span>
            : s.harness && <span>{[s.harness, s.model].filter(Boolean).join(" · ")}</span>}
        </div>
        {preview && <div className="cloud-reply" aria-busy={live}>{preview.text}</div>}
        {preview && live && <button type="button" className="cloud-ghost cloud-stop-reply" disabled={disabled}
          onClick={() => void act(() => client.cancelComputerSession(s.id), "Stop requested")}>
          <Square size={13} /> Stop reply
        </button>}
        {live && !preview && (
          <div className="cloud-job">
            <div className="cloud-job-head">
              <span className="cloud-job-glyph" aria-hidden />
              <strong>{s.job?.status_line || "Working…"}</strong>
            </div>
            {steps.length > 0 && (
              <ol>
                {steps.slice(-4).map((m) => (
                  <li key={m.seq}>
                    <time>{time(m.ts)}</time>
                    <span>{m.text}</span>
                  </li>
                ))}
              </ol>
            )}
            <div className="cloud-actions">
              <button type="button" className="cloud-ghost" disabled={disabled || checking} onClick={() => void checkProgress()}>
                <Activity size={15} /> {checking ? "Checking…" : "Check progress"}
              </button>
              <button
                type="button"
                className="cloud-ghost"
                disabled={disabled}
                onClick={() => {
                  if (confirm("Stop this task?")) void act(() => client.cancelComputerSession(s.id), "Stop requested");
                }}
              >
                <Square size={13} /> Stop
              </button>
            </div>
          </div>
        )}
        {error && (
          <div className="cloud-error-row" role="alert">
            <p className="cloud-error">{error}</p>
            {s.status === "running" && (
              <button type="button" className="cloud-chip" disabled={disabled || checking} onClick={() => void checkProgress()}>
                Try again
              </button>
            )}
          </div>
        )}
        {update && <div className="cloud-update" ref={updateRef} role="status">
          <small>{update.question === "How is it going?" ? "Progress update" : update.question} · {time(update.ts)}</small>
          <p>{update.answer}</p>
        </div>}
        {view && <Handoff s={s} act={act} client={client} disabled={disabled} />}
        {s.final_reply && <div className="cloud-reply">{s.final_reply}</div>}
        {s.error && (
          <p className="cloud-error" role="alert">
            {s.error}
          </p>
        )}
        {!live && !preview && !view && !s.final_reply && !s.error && <p className="cloud-muted">{statusWord(s)}.</p>}
      </div>
    </article>
  );
}

function DesktopWatch({ client, close, session, running, online, act, busy }: {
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
  const showFrame = useCallback((uri: string) => {
    frameRef.current = uri;
    if (frameRaf.current) return;
    frameRaf.current = requestAnimationFrame(() => {
      frameRaf.current = 0;
      setFrame(frameRef.current);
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
          showFrame("data:" + shot.mime + ";base64," + shot.data);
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
          showFrame("data:" + shot.mime + ";base64," + shot.data);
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
    {frame && <img alt="Computer desktop" src={frame} decoding="async" draggable={false} style={{cursor: armed ? "crosshair" : "default"}}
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

export function Chat({
  bot,
  thread,
  client,
  act,
  online,
  busy,
  back,
  fresh,
  started,
  opening = false,
}: {
  bot: Portrait;
  thread: ComputerSessionSummary[];
  client: TaskmasterClient;
  act: Act;
  online: boolean;
  busy: boolean;
  back: () => void;
  fresh: () => void;
  started: (s: ComputerSessionSummary) => void;
  opening?: boolean;
}) {
  const replies = useMemo(replyStore, [bot.id, client]);
  useEffect(() => {
    const sub = client.subscribeBotMessages(bot.id, { onMessage: replies.receive });
    return () => sub.close();
  }, [bot.id, client, replies]);
  const [draft, setDraft] = useState("");
  const [sendError, setSendError] = useState("");
  const [watching, setWatching] = useState(false);
  const closeWatch = useCallback(() => setWatching(false), []);
  useEffect(() => closeWatch(), [client, bot.id, online, closeWatch]);
  useEffect(() => { setSendError(""); }, [bot.id]);
  const [catalog, setCatalog] = useState<BotProvider[]>();
  const [providerError, setProviderError] = useState("");
  const [loading, setLoading] = useState(false);
  const [harness, setHarness] = useState("");
  const [model, setModel] = useState("");
  const provider = catalog?.find(p => p.id === harness);
  async function loadProviders() {
    if (loading || !online) return;
    setLoading(true);
    setProviderError("");
    try {
      setCatalog(await client.botProviders());
    } catch (e) {
      setProviderError(e instanceof Error ? e.message : "Could not load providers.");
    } finally {
      setLoading(false);
    }
  }
  const end = useRef<HTMLDivElement>(null);
  const last = thread[thread.length - 1];
  const lastHandoff = handoffView(last);
  const running = last?.status === "running";
  const secret = last?.status === "needs_human" && last.handoff?.category === "secret";
  const handoff = lastHandoff && !lastHandoff.secret ? lastHandoff : undefined;
  useEffect(() => { if (secret) closeWatch(); }, [secret, closeWatch]);
  const [autoWatch, setAutoWatch] = useState(false);
  useEffect(() => {
    if (autoWatch && handoff && online && !document.hidden) setWatching(true);
  }, [autoWatch, handoff?.scope, online]);
  const disabled = !online || busy;
  const interactionDisabled = disabled || opening;
  const composerBlocked = secret || (last?.status === "needs_human" && !lastHandoff);
  // Follow the conversation only when a turn is added or changes state.
  const tail = last ? last.id + last.status + (last.handoff?.id ?? "") : "";
  useEffect(() => {
    end.current?.scrollIntoView({ block: "end" });
  }, [tail]);

  async function send() {
    const text = draft.trim();
    if (!text || interactionDisabled || composerBlocked) return;
    setSendError("");
    const ok = await act(async () => {
      if (running) return client.steerComputerSession(last.id, text);
      const s = await client.startComputerSession({
        task: text,
        bot_id: bot.id,
        harness: harness || undefined,
        model: model || undefined,
        parent_session_id: last?.id,
      });
      if (s?.id) {
        started({
          ...s,
          id: s.id,
          task: s.task || text,
          bot_id: bot.id,
          bot_name: bot.name,
          status: s.status || "running",
          created_at: s.created_at || Date.now() / 1000,
          parent_session_id: last?.id,
        });
      }
    }, running ? "Guidance sent" : "Task started");
    if (ok) setDraft(current => current === draft ? "" : current);
    else setSendError("Message kept in the composer. Check the conversation before retrying so nothing is sent twice.");
  }

  return (
    <section className="cloud-chat" aria-label={"Chat with " + bot.name}>
      <div className="cloud-watch-head">
      <header className="cloud-chat-head">
        <button type="button" className="cloud-icon" aria-label="All bots" onClick={back}>
          <ArrowLeft size={20} />
        </button>
        <Avatar bot={bot} size={34} live={running} flat />
        <h2>{bot.name}</h2>
        {host && <button type="button" className="cloud-icon" aria-label="Native bot tools" onClick={() => native("advanced", bot.id)}>•••</button>}
        <button type="button" className="cloud-icon" aria-label="New chat" onClick={fresh} disabled={!thread.length && !opening}>
          <SquarePen size={18} />
        </button>
        <button
          type="button"
          className="cloud-icon"
          aria-label="Watch desktop"
          aria-pressed={watching}
          disabled={!online || secret || opening}
          onClick={() => setWatching(value => !value)}
        >
          <Monitor size={18} />
        </button>
      </header>
      {watching && online && !secret && !opening && <DesktopWatch key={last?.id} session={last} running={running} online={online} client={client} close={closeWatch} act={act} busy={busy} />}
      </div>
      <details className="cloud-provider" onToggle={e => {
        if (e.currentTarget.open && !catalog) void loadProviders();
      }}>
        <summary>Provider settings
          <span>{[provider?.name || bot.harness || "Bot default", harness ? model : bot.model].filter(Boolean).join(" · ")}</span>
          <ChevronDown size={15} aria-hidden />
        </summary>
        <div className="cloud-provider-fields">
          <label><input type="checkbox" checked={autoWatch} onChange={e => setAutoWatch(e.target.checked)} />
            Show desktop when this bot needs help in this chat</label>
          <small>For new tasks. Everyday chat can use Ollama on your computer.</small>
          {loading ? <p role="status">Loading providers…</p> : !catalog?.length ? <>
            <p>{!online ? "Computer offline" : providerError || "No installed providers found."}</p>
            <button type="button" className="cloud-ghost" disabled={!online} onClick={() => void loadProviders()}>Retry</button>
          </> : <>
            <label>Provider<select value={harness} onChange={e => { setHarness(e.target.value); setModel(""); }}>
              <option value="">Bot default</option>
              {catalog.map(p => <option key={p.id} value={p.id}>{p.name}</option>)}
            </select></label>
            <label>Model<select disabled={!provider?.models.length} value={model} onChange={e => setModel(e.target.value)}>
              <option value="">{provider ? "Default model" : bot.model || "Bot default"}</option>
              {provider?.models.map(m => <option key={m.id} value={m.id}>{m.name || m.id}</option>)}
            </select></label>
          </>}
        </div>
      </details>
      <div className="cloud-thread">
        {opening ? (
          <div className="cloud-hero" role="status" aria-live="polite">
            <h3>Opening conversation…</h3>
            <p>{online ? "Waiting for this exact conversation to sync from your computer." : "Reconnect to load this conversation."}</p>
          </div>
        ) : thread.length ? (
          thread.map((s) => <Turn key={s.id} replies={replies} s={s} act={act} client={client} disabled={interactionDisabled} />)
        ) : (
          <div className="cloud-hero">
            <Avatar bot={bot} size={120} />
            <h3>What should {bot.name} do?</h3>
            {(bot.tagline || bot.description) && <p>{bot.tagline || bot.description}</p>}
          </div>
        )}
        {sendError && <p className="cloud-banner cloud-chat-error" role="alert">{sendError}</p>}
        <div ref={end} />
      </div>
      <form
        className="cloud-composer"
        onSubmit={(e) => {
          e.preventDefault();
          void send();
        }}
      >
        <textarea
          rows={1}
          aria-label={opening ? "Opening conversation" : running ? "Guidance" : "Task"}
          placeholder={composerBlocked ? (secret ? "Enter secrets on your computer" : "Waiting for handoff details…") : opening ? "Opening conversation…" : running ? "Steer " + bot.name + "…" : "Ask " + bot.name}
          value={draft}
          disabled={opening || composerBlocked}
          onChange={(e) => { setDraft(e.target.value); setSendError(""); }}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing && matchMedia("(pointer: fine)").matches) {
              e.preventDefault();
              void send();
            }
          }}
        />
        <button type="submit" className="cloud-send" disabled={interactionDisabled || composerBlocked || !draft.trim()} aria-label={running ? "Send guidance" : "Send task"}>
          <ArrowUp size={20} />
        </button>
      </form>
    </section>
  );
}

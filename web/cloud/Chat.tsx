import { host, native } from "./embedded";
import { Activity, ChevronDown, ArrowLeft, ArrowUp, Monitor, Square, SquarePen } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { BotAside, BotMessageRow, BotProvider, ComputerSessionSummary } from "../../mobile/src/types";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { Avatar, type Portrait } from "./Directory";
import { statusWord, waiting } from "./model";

type Act = (fn: () => Promise<unknown>, success: string) => Promise<boolean>;

const time = (ts: number) =>
  new Date(ts * (ts < 1e12 ? 1000 : 1)).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });

function Handoff({ s, act, client, disabled }: { s: ComputerSessionSummary; act: Act; client: TaskmasterClient; disabled: boolean }) {
  const [reply, setReply] = useState("");
  const h = s.handoff!;
  return (
    <div className="cloud-handoff" role="group" aria-label="Needs your help">
      <strong>{h.reason}</strong>
      {h.instructions && <p>{h.instructions}</p>}
      {h.category === "blocked" && !h.options?.length && (
        <button className="cloud-chip" disabled={disabled}
          onClick={() => void act(() => client.resumeComputerSession(s.id, undefined, h.id), "Control returned")}>
          Return control to bot
        </button>
      )}
      {h.category === "secret" ? (
        <p className="cloud-muted">Enter secrets on your computer. They never pass through the relay.</p>
      ) : h.options?.length ? (
        <div className="cloud-actions">
          {h.options.map((option) => (
            <button
              key={option}
              className="cloud-chip"
              disabled={disabled}
              onClick={() => void act(() => client.resumeComputerSession(s.id, option, h.id), "Reply sent")}
            >
              {option}
            </button>
          ))}
        </div>
      ) : (
        <form
          className="cloud-inline-reply"
          onSubmit={(e) => {
            e.preventDefault();
            const text = reply.trim();
            if (text)
              void act(() => client.resumeComputerSession(s.id, text, h.id), "Reply sent").then((ok) => ok && setReply(""));
          }}
        >
          <input aria-label="Reply" placeholder="Reply" value={reply} onChange={(e) => setReply(e.target.value)} />
          <button className="cloud-send" disabled={disabled || !reply.trim()} aria-label="Send reply">
            <ArrowUp size={18} />
          </button>
        </form>
      )}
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
        {preview && live && <button className="cloud-ghost cloud-stop-reply" disabled={disabled}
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
              <button className="cloud-ghost" disabled={disabled || checking} onClick={() => void checkProgress()}>
                <Activity size={15} /> {checking ? "Checking…" : "Check progress"}
              </button>
              <button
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
        {error && <p className="cloud-error" role="alert">{error}</p>}
        {update && <div className="cloud-update" ref={updateRef} role="status">
          <small>{update.question === "How is it going?" ? "Progress update" : update.question} · {time(update.ts)}</small>
          <p>{update.answer}</p>
        </div>}
        {waiting(s) && <Handoff s={s} act={act} client={client} disabled={disabled} />}
        {s.final_reply && <div className="cloud-reply">{s.final_reply}</div>}
        {s.error && (
          <p className="cloud-error" role="alert">
            {s.error}
          </p>
        )}
        {!live && !preview && !waiting(s) && !s.final_reply && !s.error && <p className="cloud-muted">{statusWord(s)}.</p>}
      </div>
    </article>
  );
}

function DesktopWatch({ client, close, handoff, session, running, canReturn, act, busy }: {
  client: TaskmasterClient; close: () => void; handoff?: string; session?: string; running: boolean; canReturn: boolean; act: Act; busy: boolean;
}) {
  const [dexter, setDexter] = useState("Checking Dexter…");
  const [armed, setArmed] = useState(false);
  const [pending, setPending] = useState(false);
  const [typed, setTyped] = useState("");
  useEffect(() => {
    if (!running) setPending(false);
    if (!pending) return;
    const timer = window.setTimeout(() => setPending(false), 60000);
    return () => clearTimeout(timer);
  }, [pending, running]);
  const received = useRef(0);
  const [direct, setDirect] = useState(false);
  const [fast, setFast] = useState(false);
  const streaming = fast && !handoff;
  useEffect(() => {
    let active = true;
    void client.getDexterStatus().then(status => {
      if (active) setDexter(!status ? "Dexter unavailable" : status.running ? "Dexter running" :
        status.installed ? "Dexter installed · idle" : "Dexter not installed");
    });
    return () => { active = false; };
  }, [client]);
  useEffect(() => { setArmed(false); setTyped(""); }, [handoff]);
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
    setError("");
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
        setDirect(shot.direct === true);
        if (shot.unchanged && screenHash && (!shot.hash || shot.hash === screenHash)) {
          // The host confirmed the displayed frame is still current; keep it.
          received.current = requested;
        } else if (shot.data && /^image\/(jpeg|png|webp)$/.test(shot.mime)) {
          received.current = requested;
          screenHash = shot.hash || undefined;
          showFrame("data:" + shot.mime + ";base64," + shot.data);
        } else {
          throw Error("No desktop image. Check screen capture permissions on the computer.");
        }
        timer = window.setTimeout(refresh, 2000);
      } catch (e) {
        if (!stopped) {
          setFrame("");
          frameRef.current = "";
          setError(e instanceof Error ? e.message : "Desktop unavailable.");
          timer = window.setTimeout(refresh, 5000);
        }
      }
    }
    document.addEventListener("visibilitychange", visibility);
    window.addEventListener("pagehide", stop);
    if (streaming) {
      stream = client.subscribeDesktop(shot => {
        if (!stopped) showFrame("data:" + shot.mime + ";base64," + shot.data);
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
  }, [client, close, streaming, handoff, showFrame]);
  function input(x: number, y: number, control?: string) {
    if (!session || !handoff || busy) return;
    setArmed(false);
    void act(async () => {
      if (Date.now() - received.current > 6000) throw Error("Wait for a fresh desktop image.");
      const id = Array.from(crypto.getRandomValues(new Uint8Array(16)), b => b.toString(16).padStart(2, "0")).join("");
      if (control === "type") {
        await client.typeDuringHandoff(session, handoff, id, typed);
        setTyped("");
      } else {
        await client.clickDuringHandoff(session, handoff, id, x, y, control);
      }
    }, control ? "Control sent" : "Desktop clicked");
  }
  return <aside className="cloud-screen">
    <div><span>{error ? "Viewing stopped" : streaming ? "Desktop · Streaming" : frame ? "Desktop · Auto-refresh" : "Connecting to desktop…"}</span>
      <button className="cloud-ghost" onClick={close}>Close screen</button>
    </div>
    {direct && !error && !handoff && <label><input type="checkbox" checked={fast}
      onChange={e => setFast(e.target.checked)} />
      Live stream · direct only</label>}
    {error && <p role="alert">{error}</p>}
    {frame && <img alt="Computer desktop" src={frame} decoding="async" style={{cursor: armed ? "crosshair" : "default"}}
      onClick={event => {
        if (!armed || !handoff || !session || busy) return;
        const img = event.currentTarget;
        const rect = img.getBoundingClientRect();
        const scale = Math.min(rect.width / img.naturalWidth, rect.height / img.naturalHeight);
        const x = (event.clientX - rect.left - rect.width / 2) / (img.naturalWidth * scale) + .5;
        const y = (event.clientY - rect.top - rect.height / 2) / (img.naturalHeight * scale) + .5;
        if (!(x >= 0 && x <= 1 && y >= 0 && y <= 1)) return;
        input(Math.round(x * 999), Math.round(y * 999));
      }} />}
    <div><small>{dexter}</small>
      {handoff && frame && <button className="cloud-ghost" disabled={busy} aria-pressed={armed}
        onClick={() => setArmed(!armed)}>{armed ? "Tap desktop once · Cancel" : "Send one click"}</button>}
    </div>
    {running && session && frame && <>
      <button className="cloud-chip" disabled={busy} onClick={() =>
        void act(() => client.requestDesktopControl(session, !pending), pending ? "Request cancelled" : "Control requested")
          .then(ok => { if (ok) setPending(!pending); })}>
        {pending ? "Cancel request" : "Request control"}
      </button>
      {pending && <small> Waiting up to 60 seconds for the next desktop action.</small>}
    </>}
    {canReturn && handoff && frame && <div className="cloud-actions" role="group" aria-label="Desktop keys">
      {(["up", "down", "Tab", "Escape", "BackSpace", "Return"] as const).map(key =>
        <button className="cloud-chip" key={key} disabled={busy} onClick={() => input(0, 0, key)}>
          {key === "up" ? "Scroll up" : key === "down" ? "Scroll down" : key}
        </button>)}
    </div>}
    {direct && canReturn && handoff && frame && <form className="cloud-inline-reply"
      onSubmit={e => { e.preventDefault(); if (typed) input(0, 0, "type"); }}>
      <input aria-label="Type on computer" placeholder="Text only · no passwords" value={typed}
        disabled={busy} autoComplete="off" maxLength={256} onChange={e => setTyped(e.target.value)} />
      <button className="cloud-chip" disabled={busy || !typed}>Type</button>
    </form>}
    {canReturn && handoff && session && <button className="cloud-chip" disabled={busy}
      onClick={() => void act(() => client.resumeComputerSession(session, undefined, handoff), "Control returned")}>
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
}) {
  const replies = useMemo(replyStore, [bot.id, client]);
  useEffect(() => {
    const sub = client.subscribeBotMessages(bot.id, { onMessage: replies.receive });
    return () => sub.close();
  }, [bot.id, client, replies]);
  const [draft, setDraft] = useState("");
  const [watching, setWatching] = useState(false);
  const closeWatch = useCallback(() => setWatching(false), []);
  useEffect(() => closeWatch(), [client, bot.id, online, closeWatch]);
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
  const running = last?.status === "running";
  const secret = last?.status === "needs_human" && last.handoff?.category === "secret";
  useEffect(() => { if (secret) closeWatch(); }, [secret, closeWatch]);
  const handoff = last?.status === "needs_human" && last.handoff && last.handoff.category !== "secret" ? last.handoff.id : undefined;
  const [autoWatch, setAutoWatch] = useState(false);
  useEffect(() => {
    if (autoWatch && handoff && online && !document.hidden) setWatching(true);
  }, [autoWatch, handoff, online]);
  const disabled = !online || busy;
  // Follow the conversation only when a turn is added or changes state.
  const tail = last ? last.id + last.status : "";
  useEffect(() => {
    end.current?.scrollIntoView({ block: "end" });
  }, [tail]);

  function send() {
    const text = draft.trim();
    if (!text) return;
    void act(async () => {
      if (running) return client.steerComputerSession(last.id, text);
      const s = await client.startComputerSession({
        task: text,
        bot_id: bot.id,
        harness: harness || undefined,
        model: model || undefined,
        parent_session_id: last?.id,
      });
      started({
        ...s,
        id: s?.id || "pending-" + Date.now(),
        task: s?.task || text,
        bot_id: bot.id,
        bot_name: bot.name,
        status: s?.status || "running",
        created_at: s?.created_at || Date.now() / 1000,
        parent_session_id: last?.id,
      });
    }, running ? "Guidance sent" : "Task started").then((ok) => ok && setDraft(""));
  }

  return (
    <section className="cloud-chat" aria-label={"Chat with " + bot.name}>
      <div className="cloud-watch-head">
      <header className="cloud-chat-head">
        <button className="cloud-icon" aria-label="All bots" onClick={back}>
          <ArrowLeft size={20} />
        </button>
        <Avatar bot={bot} size={34} live={running} flat />
        <h2>{bot.name}</h2>
        {host && <button className="cloud-icon" aria-label="Native bot tools" onClick={() => native("advanced", bot.id)}>•••</button>}
        <button className="cloud-icon" aria-label="New chat" onClick={fresh} disabled={!thread.length}>
          <SquarePen size={18} />
        </button>
        <button
          className="cloud-icon"
          aria-label="Watch desktop"
          aria-pressed={watching}
          disabled={!online || secret}
          onClick={() => setWatching(value => !value)}
        >
          <Monitor size={18} />
        </button>
      </header>
      {watching && online && !secret && <DesktopWatch key={last?.id} session={last?.id} running={running} canReturn={last?.handoff?.category === "blocked" && !last.handoff.options?.length} client={client} close={closeWatch} handoff={handoff} act={act} busy={busy} />}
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
            <button className="cloud-ghost" disabled={!online} onClick={() => void loadProviders()}>Retry</button>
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
        {thread.length ? (
          thread.map((s) => <Turn key={s.id} replies={replies} s={s} act={act} client={client} disabled={disabled} />)
        ) : (
          <div className="cloud-hero">
            <Avatar bot={bot} size={120} />
            <h3>What should {bot.name} do?</h3>
            {(bot.tagline || bot.description) && <p>{bot.tagline || bot.description}</p>}
          </div>
        )}
        <div ref={end} />
      </div>
      <form
        className="cloud-composer"
        onSubmit={(e) => {
          e.preventDefault();
          send();
        }}
      >
        <textarea
          rows={1}
          aria-label={running ? "Guidance" : "Task"}
          placeholder={running ? "Steer " + bot.name + "…" : "Ask " + bot.name}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing && matchMedia("(pointer: fine)").matches) {
              e.preventDefault();
              send();
            }
          }}
        />
        <button className="cloud-send" disabled={disabled || !draft.trim()} aria-label={running ? "Send guidance" : "Send task"}>
          <ArrowUp size={20} />
        </button>
      </form>
    </section>
  );
}

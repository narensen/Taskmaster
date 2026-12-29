import { ArrowDown, ArrowLeft, ArrowUp, AudioLines, Ellipsis, Monitor, Moon, Paperclip } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { flySent } from "../src/next/motion/move";
import { usePull } from "./pull";
import type { BotProvider, ComputerSessionSummary } from "../../mobile/src/types";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { handoffView } from "../../mobile/src/handoff";
import { askedFor } from "../src/next/room/again";
import { Tiles, useFiles, type Going } from "./Attach";
import { host, native, type Gift } from "./embedded";
import { Face, moodOf, type Portrait } from "./Face";
import { touch } from "./feel";
import { Handoff } from "./Handoff";
import { lineOf, statusWord, waiting, type Act } from "./model";
import type { Queued } from "./kept";
import { Plan } from "./Plan";
import { DesktopWatch } from "./Screen";
import { Sheet } from "./Sheet";
import { Turn, replyStore, type Said } from "./Turn";

/** Turns shown at first. The older ones come with a tap, so a long chat opens as fast as a short one. */
const SHOWN = 8;
const newer = (e: unknown) => /unknown remote command|\(404\)|not found/i.test(e instanceof Error ? e.message : "");
const over = (e: unknown) => /isn.t running/i.test(e instanceof Error ? e.message : "");

/** Their names on the computer once all of them are there. Nothing when one could not be sent. */
async function arrived(files: Going[]): Promise<string[] | undefined> {
  const ids = await Promise.all(files.map((f) => f.done));
  return ids.every((id): id is string => Boolean(id)) ? ids : undefined;
}

export function Chat({ bot, thread, client, act, online, busy, direct, back, fresh, started, talk, say, queued, queue, unqueue, resend, gift, took, opening = false }: {
  bot: Portrait;
  thread: ComputerSessionSummary[];
  client: TaskmasterClient;
  act: Act;
  online: boolean;
  busy: boolean;
  /** The phone has the direct road now, so files can go. */
  direct: boolean;
  /** What was asked of this bot while the computer was away. */
  queued: Queued[];
  queue: (text: string) => void;
  unqueue: (id: string) => void;
  resend: (id: string) => void;
  /** Shared from another app, for the composer. */
  gift?: Gift;
  took: () => void;
  back: () => void;
  fresh: () => void;
  started: (s: ComputerSessionSummary) => void;
  talk: () => void;
  say: (words: string) => void;
  opening?: boolean;
}) {
  const replies = useMemo(replyStore, [bot.id, client]);
  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState("");
  const [said, setSaid] = useState<Said[]>([]);
  const { files, setFiles, add, retry, drop, given, room } = useFiles(client);
  /** Sent along with words that wait for them. */
  const [along, setAlong] = useState<string[]>([]);
  const beside = files.filter((f) => !along.includes(f.key));
  const going = files.filter((f) => along.includes(f.key));
  const [sendError, setSendError] = useState("");
  const [watching, setWatching] = useState(false);
  const [menu, setMenu] = useState(false);
  const [planning, setPlanning] = useState(false);
  const [all, setAll] = useState(false);
  const closeWatch = useCallback(() => setWatching(false), []);
  useEffect(() => closeWatch(), [client, bot.id, online, closeWatch]);
  const [harness, setHarness] = useState("");
  const [model, setModel] = useState("");
  const [autoWatch, setAutoWatch] = useState(false);

  // Shown at once. The computer's own copy takes over when it says the same.
  const [afkNow, setAfkNow] = useState<boolean>();
  const afk = afkNow ?? Boolean(bot.afk);
  useEffect(() => { if (afkNow === Boolean(bot.afk)) setAfkNow(undefined); }, [afkNow, bot.afk]);
  async function switchAfk() {
    const on = !afk;
    setAfkNow(on);
    setSendError("");
    touch(on ? "good" : "tick");
    try {
      await client.setAfk(bot.id, on);
    } catch (e) {
      setAfkNow(!on);
      setSendError(newer(e) ? "Update Taskmaster on your computer to use AFK Mode." : "Couldn’t change AFK Mode. Try again.");
    }
  }

  const last = thread[thread.length - 1];
  const lastHandoff = handoffView(last);
  // The newest open question stays right above the composer, however long the chat grows under its turn.
  const asking = useMemo(() => thread.filter((s) => waiting(s) && handoffView(s)), [thread]);
  const ask = asking[asking.length - 1];
  const running = last?.status === "running";
  // The turn that runs is named, so its words can come straight from the computer.
  const working = running ? last?.id : undefined;
  useEffect(() => {
    const sub = client.subscribeBotMessages(bot.id, { onMessage: replies.receive }, working);
    return () => sub.close();
  }, [bot.id, client, replies, working, direct]);
  useEffect(() => {
    if (!gift) return;
    setDraft((now) => [now, gift.text].filter(Boolean).join("\n\n"));
    given(gift.files);
    if (gift.problem) setSendError(gift.problem);
    took();
  }, [gift, took, given]);
  const secret = last?.status === "needs_human" && last.handoff?.category === "secret";
  const handoff = lastHandoff && !lastHandoff.secret ? lastHandoff : undefined;
  useEffect(() => { if (secret) closeWatch(); }, [secret, closeWatch]);
  useEffect(() => {
    if (autoWatch && handoff && online && !document.hidden) setWatching(true);
  }, [autoWatch, handoff?.scope, online]);
  const disabled = !online || busy || opening;
  const blocked = secret || (last?.status === "needs_human" && !lastHandoff);
  const canFile = Boolean(host) && direct && !running;

  // The newest words stay in view while the reader is at the end. One observer on one open chat.
  const scroller = useRef<HTMLDivElement>(null);
  const inner = useRef<HTMLDivElement>(null);
  const atEnd = useRef(true);
  const [away, setAway] = useState(false);
  const toEnd = (smooth = false) => {
    const el = scroller.current;
    if (el) el.scrollTo({ top: el.scrollHeight, behavior: smooth ? "smooth" : "auto" });
  };
  useLayoutEffect(() => {
    toEnd();
    const watch = new ResizeObserver(() => { if (atEnd.current) toEnd(); });
    if (inner.current) watch.observe(inner.current);
    if (scroller.current) watch.observe(scroller.current);
    return () => watch.disconnect();
  }, []);
  const tail = last ? last.id + last.status + (last.handoff?.id ?? "") : "";
  useEffect(() => {
    atEnd.current = true;
    toEnd();
  }, [tail, sending, said.length, queued.length]);

  const asked = useMemo(
    () => (last && !running ? askedFor({ ...last, bot_id: last.bot_id ?? bot.id, origin: last.origin ?? "user", step_count: last.step_count ?? 1 }, thread as Parameters<typeof askedFor>[1]) : null),
    [last, running, thread, bot.id],
  );

  async function begin(text: string, attachments: string[] = []) {
    setSending(text);
    const ok = await act(async () => {
      const s = await client.startComputerSession({
        task: text,
        bot_id: bot.id,
        harness: harness || undefined,
        model: model || undefined,
        parent_session_id: last?.id,
        attachments: attachments.length ? attachments : undefined,
      });
      if (s?.id) {
        started({
          ...s,
          task: s.task || text,
          bot_id: bot.id,
          bot_name: bot.name,
          status: s.status || "running",
          created_at: s.created_at || Date.now() / 1000,
          parent_session_id: last?.id,
        });
      }
    }, "");
    setSending("");
    touch(ok ? "sent" : "bad");
    return ok;
  }

  /** Words for a bot that is at work. The computer decides whether they are talk, a change, or for later. */
  async function tell(id: string, text: string) {
    const at = Date.now();
    setSaid((list) => [...list.slice(-19), { session: id, text, at }]);
    touch("sent");
    try {
      const { say: answer } = await client.talkComputerSession(id, text).catch(async (e) => {
        // A computer with an older Taskmaster takes the words as a change to the work.
        if (!newer(e)) throw e;
        await client.steerComputerSession(id, text, { singleAttempt: true });
        return { say: "Passed on." };
      });
      setSaid((list) => list.map((x) => (x.at === at ? { ...x, say: answer } : x)));
      return true;
    } catch (e) {
      setSaid((list) => list.filter((x) => x.at !== at));
      if (over(e)) return begin(text);
      return false;
    }
  }

  const root = useRef<HTMLElement>(null);
  usePull(root, back);
  const wrote = useRef("");
  useLayoutEffect(() => {
    const was = wrote.current;
    wrote.current = sending;
    const [column, view, box] = [inner.current, scroller.current, root.current?.querySelector("textarea")];
    const bubble = column?.querySelector<HTMLElement>(".is-sending .cloud-msg-user");
    if (sending && !was && bubble && column && view && box) flySent(bubble, box, column, view, ".cloud-msg-user");
  }, [sending]);

  async function send() {
    const text = draft.trim() || (beside.length ? "Have a look at this." : "");
    if (!text || blocked || opening || sending) return;
    if (beside.some((f) => f.problem)) {
      setSendError("One file didn’t get through. Send it again or remove it, then send your words.");
      return;
    }
    if (beside.length && (running || !online)) {
      setSendError(running ? "Files go with a new request. Send them when " + bot.name + " is done." : "Files need your computer. Your words can go now and wait for it.");
      return;
    }
    if (!online) {
      queue(text);
      setDraft("");
      touch("sent");
      return;
    }
    if (disabled) return;
    setSendError("");
    setDraft("");
    const mine = beside.map((f) => f.key);
    if (beside.length) {
      // The words are in the chat already and go out with the last of the files.
      setSending(text);
      setAlong(mine);
    }
    const ids = await arrived(beside);
    if (!ids) {
      setSending("");
      setAlong([]);
      setDraft((now) => now || text);
      setSendError("One file didn’t get through, so nothing was sent. Send it again or remove it.");
      return;
    }
    const ok = running && last ? await tell(last.id, text) : await begin(text, ids);
    setAlong([]);
    if (ok) {
      if (mine.length) setFiles((now) => now.filter((f) => !mine.includes(f.key)));
      return;
    }
    setDraft((now) => now || text);
    setSendError("Not sure that arrived. Your words are back below. Look at the chat before you send them again.");
  }

  const shown = all ? thread : thread.slice(-SHOWN);
  const ready = Boolean(draft.trim() || beside.length);
  return (
    <section ref={root} className="ph-chat" aria-label={"Chat with " + bot.name}>
      <header className="ph-chat-head">
        <button type="button" className="ph-round" aria-label="All bots" onClick={back}><ArrowLeft size={21} /></button>
        <Face bot={bot} size={42} state={moodOf(last)} travels />
        <div>
          <h2>{bot.name}</h2>
          <p>{running ? lineOf(last) : last && last.status !== "done" ? statusWord(last) : bot.tagline || "Ready"}</p>
        </div>
        <button type="button" className="ph-round" aria-label="Watch desktop" aria-pressed={watching} disabled={!online || secret || opening} onClick={() => setWatching((v) => !v)}><Monitor size={19} /></button>
        <button type="button" className="ph-round" aria-label="Chat options" onClick={() => setMenu(true)}><Ellipsis size={20} /></button>
      </header>
      <div className="ph-paper ph-talk">
        {watching && online && !secret && !opening && <DesktopWatch key={last?.id} session={last} running={running} online={online} client={client} close={closeWatch} act={act} busy={busy} />}
        <div
          className="ph-scroll"
          ref={scroller}
          onScroll={(e) => {
            const el = e.currentTarget;
            atEnd.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60;
            if (away === atEnd.current) setAway(!atEnd.current);
          }}
        >
          <div className="cloud-thread" ref={inner}>
            {thread.length > shown.length && <button type="button" className="ph-quiet ph-earlier" onClick={() => { atEnd.current = false; setAll(true); }}>{thread.length - shown.length} earlier</button>}
            {opening ? (
              <div className="cloud-hero" role="status" aria-live="polite">
                <h3>Opening conversation…</h3>
                <p>{online ? "Waiting for this exact conversation to sync from your computer." : "Reconnect to load this conversation."}</p>
              </div>
            ) : shown.length ? (
              shown.map((s) => (
                <Turn
                  key={s.id}
                  replies={replies}
                  turn={s}
                  said={said}
                  last={s === last}
                  act={act}
                  client={client}
                  disabled={disabled}
                  again={s === last && asked ? () => void begin(asked) : undefined}
                  plan={s === last && asked ? () => setPlanning(true) : undefined}
                />
              ))
            ) : !sending && !queued.length && (
              <div className="cloud-hero">
                <Face bot={bot} size={132} />
                <h3>What should {bot.name} do?</h3>
                {(bot.tagline || bot.description) && <p>{bot.tagline || bot.description}</p>}
              </div>
            )}
            {sending && (
              <article className="cloud-turn is-sending">
                <Tiles files={going} />
                <p className="cloud-msg-user">{sending}</p>
                <p className="ph-aside ph-dots" aria-label="Sending"><i /><i /><i /></p>
              </article>
            )}
            {queued.map((q) => (
              <article key={q.id} className="cloud-turn ph-queued">
                <p className="cloud-msg-user">{q.text}</p>
                <small>
                  {q.state === "unsure" ? "Not sure that arrived" : q.state === "going" ? "Sending…" : "Goes out when your computer is back"}
                  {q.state === "unsure" && <button type="button" className="ph-quiet" onClick={() => resend(q.id)}>Send again</button>}
                  {q.state !== "going" && <button type="button" className="ph-quiet" onClick={() => unqueue(q.id)}>Remove</button>}
                </small>
              </article>
            ))}
            {sendError && <p className="cloud-banner cloud-chat-error" role="alert">{sendError}</p>}
          </div>
        </div>
        {away && <div className="ph-end-at"><button type="button" className="ph-round ph-end" aria-label="Newest message" onClick={() => toEnd(true)}><ArrowDown size={19} /></button></div>}
        {ask && !opening && (
          <div className="ph-dock">
            <Handoff key={ask.id} s={ask} act={act} client={client} disabled={disabled} />
            {asking.length > 1 && <small>{asking.length - 1} more after this</small>}
          </div>
        )}
        {afk && !blocked && !ask && (
          <p className="ph-afk" role="status">{running ? bot.name + " goes on until it’s done." : "Give " + bot.name + " a goal and leave."} It only asks about payments and secrets.</p>
        )}
        <form className="cloud-composer" data-afk={afk || undefined} onSubmit={(e) => { e.preventDefault(); void send(); }}>
          <Tiles files={beside} retry={(key) => { setSendError(""); retry(key); }} drop={(key) => { setSendError(""); drop(key); }} />
          <button type="button" className="ph-round ph-moon" aria-label="AFK Mode" aria-pressed={afk} disabled={!online || opening} onClick={() => void switchAfk()}><Moon size={19} aria-hidden /></button>
          {canFile && (
            <label className="ph-round ph-attach" aria-label="Add a photo or file">
              <Paperclip size={19} aria-hidden />
              <input type="file" multiple accept="image/*,application/pdf,text/*,.csv,.docx,.xlsx,.pptx" disabled={disabled || room < 1} onChange={(e) => { setSendError(""); add(e.target.files, room); e.target.value = ""; }} />
            </label>
          )}
          <textarea
            rows={1}
            aria-label={opening ? "Opening conversation" : running ? "Guidance" : "Task"}
            placeholder={blocked ? (secret ? "Enter secrets on your computer" : "Waiting for handoff details…") : opening ? "Opening conversation…" : running ? "Talk to " + bot.name + " while it works" : afk ? "What should be done?" : "Ask " + bot.name}
            value={draft}
            disabled={opening || blocked}
            onChange={(e) => { setDraft(e.target.value); setSendError(""); }}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing && matchMedia("(pointer: fine)").matches) {
                e.preventDefault();
                void send();
              }
            }}
          />
          {ready || !online ? (
            <button type="submit" className="cloud-send" disabled={(online && disabled) || opening || blocked || !ready || Boolean(sending)} aria-label={!online ? "Send when your computer is back" : running ? "Send guidance" : "Send task"}><ArrowUp size={20} /></button>
          ) : (
            <button type="button" className="cloud-send is-talk" aria-label={"Talk to " + bot.name} disabled={disabled || blocked} onClick={talk}><AudioLines size={20} /></button>
          )}
        </form>
      </div>
      {menu && (
        <ChatMenu
          bot={bot} client={client} online={online} harness={harness} model={model} autoWatch={autoWatch}
          pick={(h, m) => { setHarness(h); setModel(m); }} watch={setAutoWatch} close={() => setMenu(false)}
          fresh={thread.length || opening ? () => { setMenu(false); setSaid([]); fresh(); } : undefined}
        />
      )}
      {planning && asked && last && (
        <Plan client={client} bot={bot} task={asked} askedAt={last.created_at} online={online} close={() => setPlanning(false)} saved={(words) => { setPlanning(false); say(words); }} />
      )}
    </section>
  );
}

function ChatMenu({ bot, client, online, harness, model, autoWatch, pick, watch, close, fresh }: {
  bot: Portrait;
  client: TaskmasterClient;
  online: boolean;
  harness: string;
  model: string;
  autoWatch: boolean;
  pick: (harness: string, model: string) => void;
  watch: (on: boolean) => void;
  close: () => void;
  fresh?: () => void;
}) {
  const [catalog, setCatalog] = useState<BotProvider[]>();
  const [problem, setProblem] = useState("");
  const [turn, setTurn] = useState(0);
  useEffect(() => {
    if (!online) return;
    let alive = true;
    setProblem("");
    client.botProviders().then((list) => alive && setCatalog(list), (e) => alive && setProblem(e instanceof Error ? e.message : "Could not load providers."));
    return () => { alive = false; };
  }, [client, online, turn]);
  const provider = catalog?.find((p) => p.id === harness);
  return (
    <Sheet title={bot.name} close={close}>
      {fresh && <button type="button" className="ph-item" onClick={fresh}><span>New chat<small>Start without what was said here</small></span></button>}
      <div className="ph-fields">
        {catalog?.length ? (
          <>
            <label>Provider
              <select value={harness} onChange={(e) => pick(e.target.value, "")}>
                <option value="">{bot.harness ? "Usual · " + bot.harness : "Usual"}</option>
                {catalog.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
              </select>
            </label>
            <label>Model
              <select disabled={!provider?.models.length} value={model} onChange={(e) => pick(harness, e.target.value)}>
                <option value="">{provider ? "Its default" : bot.model || "Usual"}</option>
                {provider?.models.map((m) => <option key={m.id} value={m.id}>{m.name || m.id}</option>)}
              </select>
            </label>
            <small>For what you ask next in this chat.</small>
          </>
        ) : problem || !online || catalog ? (
          <p className="cloud-muted">{!online ? "Your computer is offline." : problem || "No provider is installed on your computer."} {online && <button type="button" className="ph-quiet" onClick={() => setTurn((n) => n + 1)}>Try again</button>}</p>
        ) : <p className="cloud-muted" role="status">Loading providers…</p>}
      </div>
      <button type="button" className="ph-item" role="switch" aria-checked={autoWatch} onClick={() => watch(!autoWatch)}>
        <span>Show desktop when this bot needs help<small>In this chat</small></span><i className="ph-switch" aria-hidden />
      </button>
      {host && <button type="button" className="ph-item" onClick={() => { close(); native("advanced", bot.id); }}><span>All bot tools<small>Files, cards, pages and tasks</small></span></button>}
    </Sheet>
  );
}

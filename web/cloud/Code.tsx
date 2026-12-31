import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ArrowDown, ArrowLeft, ArrowUp, Ellipsis, FileDiff, GitPullRequestArrow, Paperclip, Pin, Plus, Square } from "lucide-react";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import type { BotProvider } from "../../mobile/src/types";
import { ProviderLogo, providerName } from "../src/providers/logos";
import type { CodeThread, Mode } from "../src/next/code/codeApi";
import { Tiles, useFiles } from "./Attach";
import { CodeAsk } from "./CodeAsk";
import { CodeChanges } from "./CodeChanges";
import { CodeTurn, Count } from "./CodeTurn";
import { busy, needs, useThread, type CodeCalls, type CodeList } from "./code";
import { native } from "./embedded";
import { touch } from "./feel";
import { CodePic } from "./Icons";
import { useBack } from "./layers";
import { shortAgo } from "./model";
import { usePull } from "./pull";
import { Sheet } from "./Sheet";

export type Say = (words: string, bad?: boolean) => void;
const wrong = (e: unknown) => (e instanceof Error ? e.message : "The computer did not answer.");
const MODES: { id: Mode; name: string; says: string }[] = [
  { id: "plan", name: "Plan", says: "Reads and answers. Changes nothing." },
  { id: "ask", name: "Ask first", says: "Asks before a command that does more than look." },
  { id: "free", name: "Work freely", says: "Edits and runs commands inside a sandbox." },
];

export function wordOf(t: CodeThread): string {
  if (t.admin?.length) return "Needs you at the computer";
  if (needs(t)) return "Waits for you";
  if (t.behind) return "Waits its turn";
  return { working: "Working", failed: "Did not finish", stopped: "Stopped", asking: "", idle: "" }[t.state];
}
const moodOf = (t: CodeThread) => (needs(t) ? "waiting" : t.state === "working" ? "working" : t.state === "failed" ? "failed" : "rest");

function Row({ thread: t, open }: { thread: CodeThread; open: (id: string) => void }) {
  const word = wordOf(t);
  return (
    <li>
      <button type="button" className="ph-row pc-row" data-mood={moodOf(t)} data-new={t.unread || undefined} onClick={() => open(t.id)}>
        <span className="pc-logo"><ProviderLogo id={t.engine} size={20} />{t.state === "working" && !needs(t) && <i className="ph-busy" aria-hidden />}</span>
        <span className="ph-row-copy"><strong>{t.title}</strong><small>{word ? <b data-status={moodOf(t)}>{word}</b> : t.last || t.branch || providerName(t.engine)}</small></span>
        <span className="pc-end"><time>{t.unread && <i />}{t.pinned && <Pin size={11} aria-label="Pinned" />}{shortAgo(Date.parse(t.changed))}</time><Count added={t.added} removed={t.removed} /></span>
      </button>
    </li>
  );
}

/** Threads by project. What waits for the person stands first. */
export function CodeHome({ list, problem, open, create, again }: { list?: CodeList; problem: string; open: (id: string) => void; create: () => void; again: () => void }) {
  const [away, setAway] = useState(false);
  const shown = useMemo(() => {
    const all = [...(list?.threads ?? [])].filter((t) => !t.parent).sort((a, b) => Number(b.pinned) - Number(a.pinned) || (a.changed < b.changed ? 1 : -1));
    const helped = new Set((list?.threads ?? []).filter((t) => t.parent && needs(t)).map((t) => t.parent));
    const first = all.filter((t) => needs(t) || helped.has(t.id));
    const rest = all.filter((t) => !first.includes(t) && !t.done && !t.sleeps);
    const by = (list?.projects ?? []).map((p) => ({ ...p, threads: rest.filter((t) => t.project === p.path) })).filter((p) => p.threads.length);
    return { first, by, away: all.filter((t) => !first.includes(t) && (t.done || t.sleeps)) };
  }, [list]);
  const none = list && !shown.first.length && !shown.by.length;
  return (
    <>
      {problem && <div className="cloud-banner cloud-banner-row" role="alert"><span>{problem}</span><button type="button" className="ph-quiet" onClick={again}>Try again</button></div>}
      {!list && !problem && <p className="cloud-empty" role="status">Reading your threads…</p>}
      {list && list.projects.length > 0 && <button type="button" className="cloud-primary pc-new" onClick={create}><Plus size={18} aria-hidden /> New thread</button>}
      {none && (
        <div className="cloud-hero">
          <CodePic size={84} />
          <h3>{list.projects.length ? "What should change?" : "No project yet"}</h3>
          <p>{list.projects.length ? "Say it here, and one agent works on it in your project on the computer." : "Open Code on your computer and add a folder with code in it. Then you can work on it from here."}</p>
        </div>
      )}
      {shown.first.length > 0 && <><h2 className="cloud-section">Needs you</h2><ul className="cloud-list">{shown.first.map((t) => <Row key={t.id} thread={t} open={open} />)}</ul></>}
      {shown.by.map((p) => <section key={p.path} aria-label={p.name}><h2 className="cloud-section">{p.name}{p.branch && <small>{p.branch}</small>}</h2><ul className="cloud-list">{p.threads.map((t) => <Row key={t.id} thread={t} open={open} />)}</ul></section>)}
      {shown.away.length > 0 && <button type="button" className="ph-quiet ph-earlier" aria-expanded={away} onClick={() => setAway(!away)}>{away ? "Hide what is put away" : `${shown.away.length} put away`}</button>}
      {away && <ul className="cloud-list">{shown.away.slice(0, 40).map((t) => <Row key={t.id} thread={t} open={open} />)}</ul>}
    </>
  );
}

/** Engines on the computer, asked for once somebody chooses. */
function useEngines(client: TaskmasterClient) {
  const [all, setAll] = useState<BotProvider[]>();
  useEffect(() => {
    let live = true;
    client.botProviders().then((l) => live && setAll(l.filter((p) => p.installed)), () => live && setAll([]));
    return () => { live = false; };
  }, [client]);
  return all;
}

function Pick({ client, engine, model, mode, on }: { client: TaskmasterClient; engine: string; model: string | null; mode: Mode; on: (next: { engine?: string; model?: string | null; mode?: Mode }) => void }) {
  const engines = useEngines(client);
  const mine = engines?.find((e) => e.id === engine);
  return (
    <div className="ph-fields">
      <label>Engine
        <select value={engine} onChange={(e) => on({ engine: e.target.value, model: null })}>
          {!mine && <option value={engine}>{providerName(engine)}</option>}
          {engines?.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
        </select>
      </label>
      {Boolean(mine?.models.length) && (
        <label>Model
          <select value={model ?? ""} onChange={(e) => on({ model: e.target.value || null })}>
            <option value="">Its usual one</option>
            {model && !mine!.models.some((m) => m.id === model) && <option value={model}>{model}</option>}
            {mine!.models.map((m) => <option key={m.id} value={m.id}>{m.name || m.id}</option>)}
          </select>
        </label>
      )}
      <label>It may
        <select value={mode} onChange={(e) => on({ mode: e.target.value as Mode })}>
          {MODES.map((m) => <option key={m.id} value={m.id}>{m.name}</option>)}
          {mode === "full" && <option value="full">Full access</option>}
        </select>
      </label>
      <small>{MODES.find((m) => m.id === mode)?.says ?? "No sandbox: it can do whatever you can do in a terminal."}</small>
    </div>
  );
}

export function NewThread({ client, calls, list, close, started, say }: { client: TaskmasterClient; calls: CodeCalls; list: CodeList; close: () => void; started: (t: CodeThread) => void; say: Say }) {
  const newest = useMemo(() => [...list.threads].filter((t) => !t.parent).sort((a, b) => (a.changed < b.changed ? 1 : -1))[0], [list.threads]);
  const [project, setProject] = useState(newest && list.projects.some((p) => p.path === newest.project) ? newest.project : list.projects[0]!.path);
  const [set, setSet] = useState<{ engine: string; model: string | null; mode: Mode }>({ engine: newest?.engine ?? "", model: newest?.model ?? null, mode: !newest || newest.mode === "full" ? "free" : newest.mode });
  const [own, setOwn] = useState(Boolean(newest?.branch));
  const [text, setText] = useState("");
  const [going, setGoing] = useState(false);
  const engines = useEngines(client);
  // With no thread to go by, the first engine there is.
  useEffect(() => { if (!set.engine && engines?.[0]) setSet((was) => ({ ...was, engine: engines[0]!.id })); }, [engines, set.engine]);
  const git = Boolean(list.projects.find((p) => p.path === project)?.git);
  const begin = async () => {
    setGoing(true);
    try {
      const t = await calls.start({ project, text: text.trim(), files: [], effort: null, own_branch: own && git, ...set });
      touch("sent");
      started(t);
    } catch (e) {
      touch("bad");
      say(wrong(e), true);
      setGoing(false);
    }
  };
  return (
    <Sheet title="New thread" close={close}>
      <form className="ph-new" onSubmit={(e) => { e.preventDefault(); void begin(); }}>
        <textarea rows={4} autoFocus aria-label="What should change?" placeholder="Say what is wrong, or what you want." value={text} onChange={(e) => setText(e.target.value)} />
      </form>
      <div className="ph-fields"><label>Project<select value={project} onChange={(e) => setProject(e.target.value)}>{list.projects.map((p) => <option key={p.path} value={p.path}>{p.name}</option>)}</select></label></div>
      {set.engine && <Pick client={client} {...set} on={(next) => setSet((was) => ({ ...was, ...next }))} />}
      {git && <button type="button" className="ph-item" role="switch" aria-checked={own} onClick={() => setOwn(!own)}><span>On a branch of its own<small>{own ? "Your files on the computer stay as they are" : "It changes the files in the project itself"}</small></span><i className="ph-switch" aria-hidden /></button>}
      {engines && !engines.length && !set.engine && <p className="ph-note">No engine is installed on the computer.</p>}
      <div className="ph-setup-keys"><button type="button" className="cloud-primary" disabled={!text.trim() || !set.engine || going} onClick={() => void begin()}>{going ? "Starting…" : "Start"}</button></div>
    </Sheet>
  );
}

const DRAFT = "tm.phone.code.";
const draftOf = (id: string) => { try { return localStorage.getItem(DRAFT + id) ?? ""; } catch { return ""; } };
const keepDraft = (id: string, text: string) => { try { if (text) localStorage.setItem(DRAFT + id, text); else localStorage.removeItem(DRAFT + id); } catch { /* this visit only */ } };

export function CodeRoom({ id, client, calls, list, back, open, put, say }: { id: string; client: TaskmasterClient; calls: CodeCalls; list?: CodeList; back: () => void; open: (id: string) => void; put: (t: CodeThread) => void; say: Say }) {
  const { turns, from, thread: now, ready, problem, again, older } = useThread(calls, id);
  const thread = now ?? list?.threads.find((t) => t.id === id);
  const [draft, setDraft] = useState(() => draftOf(id));
  const [sending, setSending] = useState("");
  const [menu, setMenu] = useState(false);
  const [changes, setChanges] = useState<{ turn: number | null; path?: string }>();
  const [reading, setReading] = useState(false);
  const carrier = useMemo(() => ({ sendFile: (name: string, data: string) => calls.attach(name, data).then((path) => ({ id: path, title: name })) }) as unknown as TaskmasterClient, [calls]);
  const { files, setFiles, add, retry, drop, room } = useFiles(carrier);
  useEffect(() => { const t = setTimeout(() => keepDraft(id, draft), 300); return () => clearTimeout(t); }, [id, draft]);
  useEffect(() => { if (thread?.unread) void calls.change(id, { unread: false }).then(put, () => undefined); }, [thread?.unread, calls, id, put]);
  useBack(true, back);
  const root = useRef<HTMLElement>(null);
  usePull(root, back);

  const scroller = useRef<HTMLDivElement>(null);
  const inner = useRef<HTMLDivElement>(null);
  const atEnd = useRef(true);
  const [away, setAway] = useState(false);
  const toEnd = (smooth = false) => { const el = scroller.current; el?.scrollTo({ top: el.scrollHeight, behavior: smooth ? "smooth" : "auto" }); };
  useLayoutEffect(() => {
    const watch = new ResizeObserver(() => { if (atEnd.current) toEnd(); });
    if (inner.current) watch.observe(inner.current);
    if (scroller.current) watch.observe(scroller.current);
    return () => watch.disconnect();
  }, []);

  const doing = useCallback(async (what: () => Promise<unknown>) => {
    try { await what(); touch("tick"); again(); return true; } catch (e) { touch("bad"); say(wrong(e), true); return false; }
  }, [again, say]);
  const change = (what: Parameters<CodeCalls["change"]>[1]) => doing(async () => put(await calls.change(id, what)));

  const works = Boolean(thread && busy(thread));
  const steers = Boolean(thread?.offers?.steer) && !thread?.behind && !thread?.doing;
  const sent = files.filter((f) => f.id);
  const waits = files.some((f) => !f.id && !f.problem);
  const send = async (words = draft.trim(), paths = sent.map((f) => f.id!)) => {
    if ((!words && !paths.length) || sending || waits) return;
    const mine = words === draft.trim();
    setSending(words || "The files");
    atEnd.current = true;
    if (mine) setDraft("");
    const ok = await doing(async () => put(await calls.say(id, { text: words, files: paths }, works && steers)));
    setSending("");
    if (ok) setFiles((all) => all.filter((f) => !paths.includes(f.id ?? "")));
    else if (mine) setDraft((since) => since || words);
  };
  const helpers = (list?.threads ?? []).filter((t) => t.parent === id);
  const asks = thread ? [thread, ...helpers].flatMap((t) => (t.asks ?? []).map((ask) => ({ ask, of: t }))) : [];
  const admin = thread ? [thread, ...helpers].some((t) => t.admin?.length) : false;
  const cuts = thread?.cuts ?? [];
  const cutOf = (n: number) => cuts.find(([a, b]) => a <= n && n <= b);
  const project = list?.projects.find((p) => p.path === thread?.project)?.name ?? thread?.project.split("/").pop() ?? "";
  const ready_ = Boolean(draft.trim() || sent.length);
  return (
    <section ref={root} className="ph-chat pc-chat" aria-label={thread ? `Thread ${thread.title}` : "Thread"}>
      <header className="ph-chat-head">
        <button type="button" className="ph-round" aria-label="All threads" onClick={back}><ArrowLeft size={21} /></button>
        <div><h2>{thread?.title ?? "Thread"}</h2><p>{(thread && wordOf(thread)) || [project, thread?.branch].filter(Boolean).join(" · ")}</p></div>
        {thread && thread.added + thread.removed > 0 && <button type="button" className="pc-changed" aria-label={`Changes: ${thread.added} added, ${thread.removed} removed`} onClick={() => setChanges({ turn: null })}><FileDiff size={16} aria-hidden /><Count added={thread.added} removed={thread.removed} /></button>}
        <button type="button" className="ph-round" aria-label="Thread options" disabled={!thread} onClick={() => setMenu(true)}><Ellipsis size={20} /></button>
      </header>
      <div className="ph-paper ph-talk">
        <div className="ph-scroll" ref={scroller} onScroll={(e) => {
          const el = e.currentTarget;
          atEnd.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60;
          if (away === atEnd.current) setAway(!atEnd.current);
        }}>
          <div className="cloud-thread" ref={inner} role="log" aria-busy={!ready}>
            {problem && <p className="cloud-banner cloud-chat-error" role="alert">{problem}</p>}
            {!ready && !problem && <p className="cloud-empty" role="status">Opening the thread…</p>}
            {from > 0 && <button type="button" className="ph-quiet ph-earlier" disabled={reading} onClick={() => {
              setReading(true);
              const el = scroller.current!;
              const was = el.scrollHeight - el.scrollTop;
              atEnd.current = false;
              void older().then(() => requestAnimationFrame(() => { el.scrollTop = el.scrollHeight - was; }), (e) => say(wrong(e), true)).finally(() => setReading(false));
            }}>{reading ? "Reading…" : "Earlier messages"}</button>}
            {thread && turns.map((t, i) => {
              const cut = cutOf(t.turn);
              if (cut) return cut[1] === t.turn || i === turns.length - 1 ? <p key={t.turn} className="cloud-muted pc-note">{cut[1] - cut[0] ? `${cut[1] - cut[0] + 1} messages were` : "A message was"} taken back.</p> : null;
              return <CodeTurn key={t.turn} thread={thread} turn={t} last={i === turns.length - 1} calls={calls} open={open} show={(turn, path) => setChanges({ turn, path })} again={(words, paths) => void send(words, paths)} pick={() => setMenu(true)} />;
            })}
            {sending && <article className="cloud-turn is-sending"><p className="cloud-msg-user">{sending}</p><p className="ph-aside ph-dots" aria-label="Sending"><i /><i /><i /></p></article>}
            {thread && thread.queue.length > 0 && (
              <ol className="pc-queue" aria-label="Waiting messages">
                {thread.queue.map((q, i) => q.by ? null : <li key={i + q.text}><p className="cloud-msg-user is-small">{q.text || "Files"}</p><small>Waits its turn<button type="button" className="ph-quiet" onClick={() => void doing(async () => { const back = await calls.unqueue(id, i); setDraft((was) => [was, back.text].filter(Boolean).join("\n")); })}>Take back</button></small></li>)}
              </ol>
            )}
          </div>
        </div>
        {away && <div className="ph-end-at"><button type="button" className="ph-round ph-end" aria-label="Newest message" onClick={() => toEnd(true)}><ArrowDown size={19} /></button></div>}
        {asks[0] && <div className="ph-dock"><CodeAsk key={asks[0].ask.id} ask={asks[0].ask} who={asks[0].of.id === id ? providerName(asks[0].of.engine) : `The helper “${asks[0].of.title}”`} answer={(a) => doing(() => calls.answer(asks[0]!.of.id, asks[0]!.ask.id, a))} />{asks.length > 1 && <small>{asks.length - 1} more after this</small>}</div>}
        {admin && <p className="ph-afk" role="status">It needs your administrator password or a secret. Answer that in Code on your computer.</p>}
        {thread?.doing && <p className="ph-afk" role="status">{thread.doing}…</p>}
        <form className="cloud-composer" onSubmit={(e) => { e.preventDefault(); void send(); }}>
          <Tiles files={files} retry={retry} drop={drop} />
          <label className="ph-round ph-attach" aria-label="Add a photo or file"><Paperclip size={19} aria-hidden /><input type="file" multiple disabled={room < 1} onChange={(e) => { add(e.target.files, room); e.target.value = ""; }} /></label>
          <textarea rows={1} aria-label="Message" placeholder={works && steers ? "Say something while it works" : works ? "Say what comes next" : "What next?"} value={draft} onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing && matchMedia("(pointer: fine)").matches) { e.preventDefault(); void send(); } }} />
          {works && !ready_ ? <button type="button" className="cloud-send" aria-label="Stop" onClick={() => void doing(() => calls.stop(id))}><Square size={16} fill="currentColor" /></button>
            : <button type="submit" className="cloud-send" aria-label="Send" disabled={!ready_ || waits || Boolean(sending) || !thread}><ArrowUp size={20} /></button>}
        </form>
      </div>
      {menu && thread && (
        <Sheet title={thread.title} close={() => setMenu(false)}>
          <button type="button" className="ph-item" onClick={() => { setMenu(false); setChanges({ turn: null }); }}><FileDiff size={19} aria-hidden /><span>Changes<small>Everything this thread changed</small></span></button>
          {thread.pr && <button type="button" className="ph-item" onClick={() => native("link", thread.pr)}><GitPullRequestArrow size={19} aria-hidden /><span>Pull request<small>Opens in your browser</small></span></button>}
          <Pick client={client} engine={thread.engine} model={thread.model} mode={thread.mode} on={(next) => void change(next)} />
          <button type="button" className="ph-item" role="switch" aria-checked={thread.pinned} onClick={() => void change({ pinned: !thread.pinned })}><span>Keep at the top</span><i className="ph-switch" aria-hidden /></button>
          <button type="button" className="ph-item" disabled={works} onClick={() => { setMenu(false); void change({ done: !thread.done }).then((ok) => { if (ok && !thread.done) back(); }); }}><span>{thread.done ? "Bring back" : "Done, put away"}<small>{works ? "Not while it works" : thread.done ? "Into the list again" : "It stays under “put away”"}</small></span></button>
        </Sheet>
      )}
      {changes && thread && <CodeChanges calls={calls} thread={thread} turn={changes.turn} path={changes.path} close={() => setChanges(undefined)} />}
    </section>
  );
}

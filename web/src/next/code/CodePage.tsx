import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type MouseEvent } from "react";
import { ArrowLeft, FileDiff, Folder, GitBranch, MoreHorizontal, SquareTerminal, Target, X } from "lucide-react";
import { MOD } from "../../desktop";
import { openLinkedFile } from "../../fileLinks";
import { providerName } from "../../providers/logos";
import { still, travel } from "../motion/move";
import { followEnd, type Follower } from "../room/follow";
import { go } from "../store/router";
import { store } from "../store/clientStore";
import { Select } from "../ui/Select";
import { Changes } from "./Changes";
import { code, type CodeThread, type Place, type Said } from "./codeApi";
import { codeStore, complain, keepChoice, readChoice, useCode, type Choice } from "./codeStore";
import { Compose, type Setting, type Writer } from "./Compose";
import { Menu } from "./Menu";
import { shortCount, type Turn } from "./threadLog";
import { ThreadList, sorted } from "./ThreadList";
import { Count, fileName, TurnView, type TurnDoes } from "./TurnView";
import "./code.css";

const Term = lazy(() => import("./Term").then((m) => ({ default: m.Term })));
const FilePicker = lazy(() => import("../ui/FilePicker").then((m) => ({ default: m.FilePicker })));
const NO_TURNS: Turn[] = [];
const pathOf = (id: string) => `/code/${encodeURIComponent(id)}`;

type Side = { show: "changes" | "terminal"; turn: number | null; path: string | null } | null;
interface Props { threadId: string | null; fresh: boolean; composerRef: React.RefObject<HTMLTextAreaElement | null>; onMobileBack: () => void }

/** Coding with one agent at a time, in one project at a time. */
export function CodePage({ threadId, fresh, composerRef, onMobileBack }: Props) {
  const threads = useCode((s) => s.threads);
  const projects = useCode((s) => s.projects);
  const ready = useCode((s) => s.ready);
  const problem = useCode((s) => s.problem);
  const away = useCode((s) => s.away);
  const [adding, setAdding] = useState(false);
  const [wants, setWants] = useState<string | null>(null);
  const thread = threads.find((t) => t.id === threadId) ?? null;

  useEffect(() => codeStore.follow(threadId), [threadId]);
  useEffect(() => () => codeStore.leave(), []);

  const start = useCallback((project?: string) => { if (project) setWants(project); go("/code/new"); }, []);
  const add = (path: string) => {
    setAdding(false);
    code.addProject(path).then(async (r) => { await codeStore.load(); start(r.path); }, (e) => complain(e, "That folder could not be added."));
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!e.altKey || e.ctrlKey || e.metaKey) return;
      if (e.code === "KeyN") { e.preventDefault(); return start(thread?.project); }
      if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
      e.preventDefault();
      const all = projects.flatMap((p) => sorted(threads.filter((t) => t.project === p.path && !t.done)));
      const next = all[Math.max(0, Math.min(all.length - 1, all.findIndex((t) => t.id === threadId) + (e.key === "ArrowDown" ? 1 : -1)))];
      if (next) go(pathOf(next.id));
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [threads, projects, threadId, thread?.project, start]);

  return (
    <section className="tm-code tm-page" data-at={threadId ? "thread" : fresh ? "new" : "list"} aria-label="Code" data-testid="code-page">
      <ThreadList current={threadId} onNew={start} onAddProject={() => setAdding(true)}
        back={<button type="button" className="tm-icon-btn tm-mobile-back" aria-label="Back to list" onClick={onMobileBack}><ArrowLeft size={16} aria-hidden /></button>} />
      {away && ready && <p className="tm-code-off" role="status">Reconnecting…</p>}
      {threadId ? (thread ? <ThreadRoom thread={thread} composerRef={composerRef} />
        : <div className="tm-code-room"><p className="tm-code-quiet">{problem ?? (ready ? "This thread is not there any more." : "")}</p></div>)
        : <Fresh composerRef={composerRef} wants={wants} onAddProject={() => setAdding(true)} problem={problem} ready={ready} />}
      {adding && <Suspense fallback={null}><FilePicker title="Choose the project’s folder" action="Use this folder" onFolder={add} onClose={() => setAdding(false)} /></Suspense>}
    </section>
  );
}

function Fresh({ composerRef, wants, onAddProject, problem, ready }: { composerRef: Props["composerRef"]; wants: string | null; onAddProject: () => void; problem: string | null; ready: boolean }) {
  const projects = useCode((s) => s.projects);
  const engines = useCode((s) => s.engines);
  const looked = useCode((s) => s.looked);
  const [choice, setChoice] = useState<Partial<Choice>>(() => readChoice());
  const [about, setAbout] = useState<{ places: Place[]; ms: number } | null>(null);
  const [text, setText] = useState("");
  const writer = useRef<Writer>(null);
  const project = projects.find((p) => p.path === (wants ?? choice.project)) ?? projects[0] ?? null;
  const engine = engines.find((e) => e.id === choice.engine) ?? engines[0];
  const setting: Setting = { engine: engine?.id ?? choice.engine ?? "", model: !engine || engine.id === choice.engine ? choice.model ?? null : null, effort: choice.effort ?? null, mode: choice.mode ?? "free" };
  const put = useCallback((next: Partial<Choice>) => { setChoice((was) => ({ ...was, ...next })); keepChoice(next); }, []);
  useEffect(() => { if (wants) put({ project: wants }); }, [wants, put]);
  useEffect(() => composerRef.current?.focus(), [composerRef, project?.path]);

  // What the request seems to be about, once per pause in typing.
  const root = project?.path ?? null;
  useEffect(() => {
    const q = text.trim();
    if (!root || q.length < 12) return setAbout(null);
    let live = true;
    const timer = window.setTimeout(() => code.about(root, q).then((a) => live && setAbout(a), () => live && setAbout(null)), 320);
    return () => { live = false; window.clearTimeout(timer); };
  }, [text, root]);

  const send = async (said: Said) => {
    if (!project) return false;
    try {
      const thread = await code.start({ project: project.path, text: said.text, files: said.files ?? [], ...setting, own_branch: Boolean(choice.own_branch) && project.git });
      codeStore.put(thread);
      go(pathOf(thread.id));
      return true;
    } catch (e) {
      complain(e, "The thread could not start.");
      return false;
    }
  };
  const seen = about?.places.slice(0, 5) ?? [];
  return (
    <div className="tm-code-room is-fresh">
      <header className="tm-page-head tm-code-head is-bare"><button type="button" className="tm-icon-btn tm-code-tolist" aria-label="Threads" onClick={() => go("/code")}><ArrowLeft size={16} aria-hidden /></button></header>
      <div className="tm-code-start">
        {problem && <p className="tm-problem" role="alert">{problem} <button type="button" className="tm-btn-text" onClick={() => void codeStore.load()}>Try again</button></p>}
        {project ? (
          <>
            <h2>What should change in <Select className="tm-code-project" aria-label="Project" value={project.path} options={projects.map((p) => ({ value: p.path, label: p.name, note: p.branch ?? "" }))} onChange={(path) => put({ project: path })} data-testid="code-project" />?</h2>
            <Compose ref={writer} draftKey={`new:${project.path}`} root={project.path} engines={engines} looking={!looked} setting={setting} onSetting={put} place={project.git ? (choice.own_branch ? "branch" : "here") : null} onPlace={(p) => put({ own_branch: p === "branch" })}
              busy={false} placeholder="Say what is wrong, or what you want. @ names a file." onSend={send} onText={setText} inputRef={composerRef} />
            <div className="tm-code-about" data-on={seen.length > 0 || undefined} data-testid="code-about">
              {seen.length > 0 && <><p><Target size={13} strokeWidth={1.9} aria-hidden /> Likely about</p>{seen.map((p) => <button key={p.path} type="button" title={p.path} onClick={() => writer.current?.add(`${p.path} `)}><b className="tm-mono">{fileName(p.path)}</b>{p.names[0] && <small className="tm-mono">{p.names[0][0]}</small>}</button>)}</>}
            </div>
            {!project.git && <p className="tm-code-quiet">This folder is not a git repository, so changes cannot be shown or taken back here.</p>}
          </>
        ) : ready && (
          <div className="tm-code-none">
            <h2>Which project?</h2>
            <p>Pick a folder with code in it. You talk to one agent about it, see each change, and can go back to before any message.</p>
            <button type="button" className="tm-btn-accent" onClick={onAddProject}><Folder size={14} aria-hidden /> Choose a folder</button>
          </div>
        )}
      </div>
    </div>
  );
}

function ThreadRoom({ thread, composerRef }: { thread: CodeThread; composerRef: Props["composerRef"] }) {
  const open = useCode((s) => s.open);
  const engines = useCode((s) => s.engines);
  const mine = open?.id === thread.id ? open : null;
  const turns = mine?.turns ?? NO_TURNS;
  const [side, setSide] = useState<Side>(null);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const [older, setOlder] = useState(false);
  const scroller = useRef<HTMLDivElement>(null);
  const column = useRef<HTMLDivElement>(null);
  const panel = useRef<HTMLElement>(null);
  const follow = useRef<Follower | null>(null);
  const writer = useRef<Writer>(null);
  const busy = thread.state === "working" || thread.state === "asking";
  const id = thread.id;

  useLayoutEffect(() => {
    if (!scroller.current || !column.current) return;
    const f = followEnd(scroller.current, column.current, still);
    follow.current = f;
    f.toEnd(true);
    return () => { f.dispose(); follow.current = null; };
  }, [id]);
  useEffect(() => { if (thread.unread) void code.change(id, { unread: false }).then((t) => codeStore.put(t), () => undefined); }, [id, thread.unread]);
  useLayoutEffect(() => { if (matchMedia("(min-width: 769px)").matches) composerRef.current?.focus(); }, [id, composerRef]);

  // Older messages go in above. The reader stays where they are.
  const above = useRef<number | null>(null);
  useLayoutEffect(() => {
    if (above.current === null || !scroller.current) return;
    follow.current?.shift(scroller.current.scrollHeight - above.current);
    above.current = null;
  }, [mine?.from]);
  const more = () => {
    setOlder(true);
    above.current = scroller.current?.scrollHeight ?? null;
    follow.current?.release();
    codeStore.older().catch((e) => { above.current = null; complain(e, "The earlier messages could not be read."); }).finally(() => setOlder(false));
  };

  // On a narrow screen the list makes room for the panel. The conversation glides to its new place.
  const room = useRef<HTMLDivElement>(null);
  const left = useRef<number | null>(null);
  const beside = Boolean(side);
  useLayoutEffect(() => {
    const page = room.current?.closest<HTMLElement>(".tm-code");
    page?.toggleAttribute("data-side", beside);
    const now = room.current?.getBoundingClientRect().left ?? 0;
    if (left.current !== null) {
      if (room.current) travel(room.current, left.current - now, 0);
      if (beside && panel.current) travel(panel.current, 60, 0);
    }
    left.current = now;
    return () => page?.removeAttribute("data-side");
  }, [beside]);
  const show = useCallback((what: "changes" | "terminal") => setSide((was) => (was?.show === what ? null : { show: what, turn: null, path: null })), []);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.altKey || e.shiftKey) return;
      const what = { j: "terminal", e: "changes" }[e.key.toLowerCase()] as "terminal" | "changes" | undefined;
      if (what) { e.preventDefault(); show(what); }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [show]);

  const send = useCallback(async (said: Said, now: boolean) => {
    follow.current?.toEnd();
    try {
      codeStore.put(await code.say(id, said, now));
      return true;
    } catch (e) {
      complain(e, "The message did not go.");
      return false;
    }
  }, [id]);
  const change = useCallback((next: Partial<Setting>) => {
    keepChoice(next);
    return code.change(id, next).then((t) => codeStore.put(t), (e) => complain(e, "That could not be saved."));
  }, [id]);

  const does = useMemo<TurnDoes>(() => ({
    changes: (turn, path) => setSide({ show: "changes", turn, path: path ?? null }),
    back: (turn, undo) => void code.restore(id, turn, undo).catch((e) => complain(e, "The files could not be brought back.")),
    again: (turn) => {
      const person = turn.entries.find((e) => e.kind === "person");
      if (person) void send({ text: person.text ?? "", files: (person.files as string[] | undefined) ?? [] }, false);
    },
    switchEngine: () => writer.current?.pickEngine(),
    build: () => void change({ mode: "free" }).then(() => send({ text: "Build it as planned." }, false)),
  }), [id, send, change]);

  // The agent names files the way they are called inside the project.
  const openFile = (e: MouseEvent) => {
    const href = (e.target as Element).closest?.("a.tm-md-link")?.getAttribute("href");
    if (!href || /^(https?:|www\.|file:|[/~])/i.test(href)) return;
    e.preventDefault();
    e.stopPropagation();
    openLinkedFile(`${thread.cwd}/${href.replace(/^\.\//, "")}`);
  };
  const asks = thread.asks ?? [];
  const unqueue = (i: number) => void code.unqueue(id, i).then((said) => writer.current?.add(said.text), (e) => complain(e, "It was already sent."));
  return (
    <>
      <div className="tm-code-room" ref={room} data-side={side ? "" : undefined}>
        <header className="tm-page-head tm-code-head">
          <button type="button" className="tm-icon-btn tm-code-tolist" aria-label="Threads" data-tip="Threads" onClick={() => (side ? setSide(null) : go("/code"))}><ArrowLeft size={16} aria-hidden /></button>
          <div className="tm-code-head-words">
            <h2 title={thread.title}>{thread.title}</h2>
            <p className="tm-tabular">{thread.branch ? <GitBranch size={12} aria-hidden /> : <Folder size={12} aria-hidden />}<span className="tm-mono">{thread.branch ?? fileName(thread.project)}</span>{thread.tokens > 0 && <span>{shortCount(thread.tokens)} tokens</span>}</p>
          </div>
          <div className="tm-code-head-do">
            <button type="button" className="tm-code-tab" aria-pressed={side?.show === "changes"} onClick={() => show("changes")} data-tip="Changes" data-keys={`${MOD} E`} data-testid="code-show-changes"><FileDiff size={15} strokeWidth={1.8} aria-hidden /><span>Changes</span><Count added={thread.added} removed={thread.removed} /></button>
            <button type="button" className="tm-code-tab" aria-pressed={side?.show === "terminal"} onClick={() => show("terminal")} data-tip="Terminal" data-keys={`${MOD} J`} data-testid="code-show-terminal"><SquareTerminal size={15} strokeWidth={1.8} aria-hidden /><span>Terminal</span></button>
            <button type="button" className="tm-icon-btn" aria-label="More" onClick={(e) => { const r = e.currentTarget.getBoundingClientRect(); setMenu({ x: r.right - 260, y: r.bottom + 6 }); }}><MoreHorizontal size={16} aria-hidden /></button>
          </div>
        </header>
        <div className="tm-code-scroll" ref={scroller} tabIndex={-1} data-testid="code-scroll">
          <div className="tm-code-column" ref={column} onClickCapture={openFile} role="log" aria-label="Conversation" aria-busy={!mine?.ready}>
            {mine && mine.from > 0 && <button type="button" className="tm-btn-subtle tm-code-older" disabled={older} onClick={more}>{older ? "Reading…" : "Show earlier messages"}</button>}
            {turns.map((t, i) => <TurnView key={t.turn} thread={thread} turn={t} last={i === turns.length - 1} does={does} />)}
          </div>
        </div>
        <div className="tm-code-dock">
          {asks.map((ask) => (
            <div key={ask.id} className="tm-code-ask" role="alertdialog" aria-label="The agent asks" data-testid="code-ask">
              <p>{providerName(thread.engine)} wants to {ask.command ? "run" : ask.url ? "open" : `use ${ask.tool}`}</p>
              <pre className="tm-mono">{ask.command ?? ask.url ?? (ask.paths ?? []).join("\n")}</pre>
              <div>
                <button type="button" className="tm-btn-accent" onClick={() => void code.answer(id, ask.id, true, false).catch((e) => complain(e, "The answer did not arrive."))}>Yes</button>
                <button type="button" className="tm-btn-subtle" onClick={() => void code.answer(id, ask.id, true, true).catch((e) => complain(e, "The answer did not arrive."))}>Yes to all for this message</button>
                <button type="button" className="tm-btn-subtle" onClick={() => void code.answer(id, ask.id, false, false).catch((e) => complain(e, "The answer did not arrive."))}>No</button>
              </div>
            </div>
          ))}
          {thread.behind && <p className="tm-code-behind" role="status" data-testid="code-behind">Waits until “{thread.behind}” is done, because both work in {fileName(thread.cwd)}. A thread on a branch of its own does not have to wait.</p>}
          <Compose ref={writer} draftKey={id} root={thread.cwd} engines={engines} setting={thread} onSetting={(next) => void change(next)} busy={busy} asking={asks.length > 0}
            placeholder={busy ? "Say what comes next. It waits its turn." : thread.mode === "plan" ? "Ask, or plan the next step" : "What next?"} onSend={send} inputRef={composerRef}
            onStop={() => void code.stop(id).catch((e) => complain(e, "It could not be stopped."))}
            above={thread.queue.length > 0 && (
              <ol className="tm-code-queue" aria-label="Waiting messages">
                {thread.queue.map((q, i) => <li key={`${i}${q.text}`}><span>{q.text || (q.files ?? []).map(fileName).join(", ")}</span><button type="button" className="tm-btn-text" onClick={() => unqueue(i)}>Take back</button></li>)}
                {!busy && <li className="is-do"><button type="button" className="tm-btn-text" onClick={() => void code.unqueue(id, 0).then((q) => send(q, false), (e) => complain(e, "It was already sent."))}>Send the first one</button></li>}
              </ol>
            )} />
        </div>
      </div>
      {side && (
        <aside className="tm-code-side" ref={panel} aria-label={side.show === "changes" ? "Changes" : "Terminal"} data-testid="code-side">
          <header className="tm-page-head tm-code-side-head">
            <h3>{side.show === "changes" ? "Changes" : "Terminal"}</h3>
            <button type="button" className="tm-icon-btn" aria-label="Close" onClick={() => setSide(null)}><X size={16} aria-hidden /></button>
          </header>
          {side.show === "changes"
            ? <Changes thread={thread} turn={side.turn} path={side.path} onTurn={(turn) => setSide({ show: "changes", turn, path: null })} onRef={(ref) => writer.current?.add(ref)} onAsk={(text) => void send({ text }, false)} />
            : <Suspense fallback={null}><Term threadId={id} /></Suspense>}
        </aside>
      )}
      {menu && <Menu at={menu} title={thread.title} onClose={() => setMenu(null)} items={[
        { label: thread.pinned ? "Unpin" : "Pin to the top", run: () => void code.change(id, { pinned: !thread.pinned }).then((t) => codeStore.put(t)) },
        { label: thread.done ? "Bring back" : "Done, put away", run: () => void code.change(id, { done: !thread.done }).then((t) => { codeStore.put(t); if (t.done) go("/code"); }) },
        { label: "Copy the folder’s path", run: () => void navigator.clipboard?.writeText(thread.cwd).then(() => store.pushNotice("Copied.")) },
        ...(thread.branch ? [{ label: "Copy the branch’s name", run: () => void navigator.clipboard?.writeText(thread.branch!).then(() => store.pushNotice("Copied.")) }] : []),
      ]} />}
    </>
  );
}

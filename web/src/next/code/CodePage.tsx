import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type MouseEvent } from "react";
import { AppWindow, ArrowDown, ArrowLeft, ArrowUp, CornerLeftUp, FileDiff, Files as FilesIcon, Folder, GitBranch, GitPullRequestArrow, MoreHorizontal, Play, SquareTerminal, Target, X } from "lucide-react";
import { MOD } from "../../desktop";
import { openLinkedFile } from "../../fileLinks";
import { typing } from "../../keys";
import { providerName } from "../../providers/logos";
import { still, travel } from "../motion/move";
import { followEnd, type Follower } from "../room/follow";
import { go } from "../store/router";
import { store } from "../store/clientStore";
import { AdminCard } from "../ui/AdminCard";
import { Select } from "../ui/Select";
import { BranchMenu } from "./Branches";
import { Changes, type Want } from "./Changes";
import { code, type CodeThread, type OpenPull, type Place, type Said } from "./codeApi";
import { codeStore, complain, keepChoice, offerDeeds, readChoice, useCode, type Choice } from "./codeStore";
import { Compose, type Setting, type Writer } from "./Compose";
import { openInEditor, useEditor } from "./outside";
import { Files } from "./Files";
import { FindBar } from "./FindBar";
import { AskCard } from "./Asks";
import { atWork } from "./Helpers";
import { Left, Memory, Plan } from "./Live";
import { Menu, type MenuItem } from "./Menu";
import { notesOf, placeOf, setNotes, useNotes, withNotes } from "./notes";
import { Preview } from "./Preview";
import { Pull } from "./Pull";
import { RunMenu } from "./RunMenu";
import { useRuns } from "./runs";
import { PathMenu, placeIn } from "./PathMenu";
import { Quote } from "./Quote";
import { keepRead, readUpTo } from "./readUpTo";
import { snooze, snoozeItems } from "./snooze";
import { byBot, shortCount, type Turn } from "./threadLog";
import { inOrder, putAway, ThreadList } from "./ThreadList";
import { Count, Cut, fileName, TurnView, type TurnDoes } from "./TurnView";
import "./code.css";

const Term = lazy(() => import("./Term").then((m) => ({ default: m.Term })));
const FilePicker = lazy(() => import("../ui/FilePicker").then((m) => ({ default: m.FilePicker })));
const NO_TURNS: Turn[] = [];
const pathOf = (id: string) => `/code/${encodeURIComponent(id)}`;

/** Whether this is the turn that entry `n` came into. */
const holds = (t: Turn, n: number) => t.entries[0]!.n <= n && t.entries.at(-1)!.n >= n;

/** Where the reader was in each thread, and how much of it was there. */
const places = new Map<string, { turn: string; off: number }>();
/** Something lies over the page and takes the keys. */
const covered = (at: EventTarget | null) => Boolean(document.querySelector("dialog[open], .tm-palette, .tm-menu-at, [role=listbox]")) || (at instanceof Element && Boolean(at.closest("[role=menu], [role=dialog]")));

type Shows = "changes" | "terminal" | "files" | "pull" | "preview";
const TITLES: Record<Shows, string> = { changes: "Changes", terminal: "Terminal", files: "Files", pull: "Pull request", preview: "Preview" };
type Side = { show: Shows; turn: number | null; path: string | null; line?: { n: number; at: number } | null; terminal?: { id: string } | null; url?: string | null } | null;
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
      const mod = e.ctrlKey || e.metaKey;
      if (mod && !e.altKey && !e.shiftKey && /^Digit[1-9]$/.test(e.code)) {
        const to = inOrder(projects, threads)[Number(e.code.slice(5)) - 1];
        if (to) { e.preventDefault(); go(pathOf(to.id)); }
        return;
      }
      // Typing anywhere writes the message. The box has the focus before the letter lands.
      if (!e.altKey && !e.isComposing && !typing(e.target) && (mod ? e.key.toLowerCase() === "v" : e.key.length === 1 && e.key !== " " && e.key !== "/") && !covered(e.target)) return composerRef.current?.focus();
      if (!e.altKey || mod) return;
      if (e.code === "KeyN") { e.preventDefault(); return start(thread?.project); }
      if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
      e.preventDefault();
      const all = inOrder(projects, threads);
      const next = all[Math.max(0, Math.min(all.length - 1, all.findIndex((t) => t.id === threadId) + (e.key === "ArrowDown" ? 1 : -1)))];
      if (next) go(pathOf(next.id));
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [threads, projects, threadId, thread?.project, start, composerRef]);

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

  const owns = Boolean(choice.own_branch) && Boolean(project?.git);
  /** The branch the new one starts from. Null: the one the project is on. */
  const [from, setFrom] = useState<{ name: string; remote: boolean; pull?: OpenPull } | null>(null);
  const [branches, setBranches] = useState<{ x: number; y: number } | null>(null);
  useEffect(() => setFrom(null), [root]);
  const send = async (said: Said) => {
    if (!project) return false;
    try {
      const thread = await code.start({ project: project.path, text: said.text, files: said.files ?? [], ...setting, own_branch: owns, ...(owns && from ? (from.pull ? { pull: from.pull.number } : { from: from.name, fetch: from.remote }) : {}) });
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
            <Compose ref={writer} draftKey={`new:${project.path}`} root={project.path} project={project.path} engines={engines} looking={!looked} setting={setting} onSetting={put} place={project.git ? (choice.own_branch ? "branch" : "here") : null} onPlace={(p) => put({ own_branch: p === "branch" })}
              busy={false} placeholder="Say what is wrong, or what you want. @ names a file." onSend={send} onText={setText} inputRef={composerRef} />
            {owns && <p className="tm-code-from">{from?.pull ? "On the branch of " : "A new branch from "}<button type="button" className="tm-btn-text tm-mono" onClick={(e) => { const r = e.currentTarget.getBoundingClientRect(); setBranches({ x: r.left, y: r.bottom + 6 }); }} data-testid="code-from">{from?.name ?? project.branch ?? "where the project is"}</button>{from?.pull ? <>, “{from.pull.title}”. What you push goes there.</> : from?.remote && ", as new as it is on the server"}</p>}
            {branches && <BranchMenu at={branches} title="Start from" now={from?.name ?? project.branch} load={() => code.branchesOf(project.path)} loadPulls={() => code.pullsOf(project.path)} onPull={(p) => setFrom({ name: `#${p.number}`, remote: true, pull: p })} onPick={(b) => setFrom({ name: b.name, remote: b.remote })} onClose={() => setBranches(null)} />}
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

const WIDTH = "taskmaster.code.side.v1";
const readWidth = (): number | null => {
  try { return Number(localStorage.getItem(WIDTH)) || null; } catch { return null; }
};

/** The edge between the conversation and the panel. It is dragged, moved with the arrow keys, and pressed twice for the usual width. */
function Edge({ of, width, onWidth }: { of: React.RefObject<HTMLElement | null>; width: number | null; onWidth: (width: number | null) => void }) {
  const hold = useRef<{ x: number; was: number } | null>(null);
  const fit = (w: number) => Math.round(Math.max(320, Math.min(w, (of.current?.parentElement?.clientWidth ?? 1200) - 380)));
  const keep = (w: number | null) => {
    onWidth(w);
    try { if (w) localStorage.setItem(WIDTH, String(w)); else localStorage.removeItem(WIDTH); } catch { /* A private window forgets. */ }
  };
  const now = () => of.current?.offsetWidth ?? 500;
  return (
    <div className="tm-code-edge" role="separator" aria-orientation="vertical" aria-label="Width of the panel" aria-valuenow={width ?? undefined} tabIndex={0}
      onPointerDown={(e) => { if (e.button) return; e.preventDefault(); e.currentTarget.setPointerCapture(e.pointerId); hold.current = { x: e.clientX, was: now() }; }}
      // The width is written to the panel itself while it moves, so the conversation is not drawn anew for each step.
      onPointerMove={(e) => { if (hold.current && of.current) of.current.style.width = `${fit(hold.current.was + hold.current.x - e.clientX)}px`; }}
      onPointerUp={(e) => { if (hold.current && Math.abs(hold.current.x - e.clientX) > 2) keep(now()); hold.current = null; }}
      onDoubleClick={() => { of.current?.style.removeProperty("width"); keep(null); }}
      onKeyDown={(e) => { if (e.key === "ArrowLeft" || e.key === "ArrowRight") { e.preventDefault(); keep(fit(now() + (e.key === "ArrowLeft" ? 40 : -40))); } }} />
  );
}

function ThreadRoom({ thread, composerRef }: { thread: CodeThread; composerRef: Props["composerRef"] }) {
  const open = useCode((s) => s.open);
  const engines = useCode((s) => s.engines);
  const mine = open?.id === thread.id ? open : null;
  const editor = useEditor();
  const turns = mine?.turns ?? NO_TURNS;
  const [side, setSide] = useState<Side>(null);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const [back, setBack] = useState<{ x: number; y: number; turn: number } | null>(null);
  const [putOff, setPutOff] = useState<{ x: number; y: number } | null>(null);
  const [older, setOlder] = useState(false);
  const [width, setWidth] = useState(readWidth);
  const scroller = useRef<HTMLDivElement>(null);
  const column = useRef<HTMLDivElement>(null);
  const panel = useRef<HTMLElement>(null);
  const follow = useRef<Follower | null>(null);
  const writer = useRef<Writer>(null);
  const busy = thread.state === "working" || thread.state === "asking";
  /** How many entries there were when the reader went up. Null while the page follows the end. */
  const [from, setFrom] = useState<number | null>(null);
  const [finding, setFinding] = useState(false);
  const [naming, setNaming] = useState<string | null>(null);
  const total = useRef(0);
  total.current = (turns.at(-1)?.entries.at(-1)?.n ?? -1) + 1;
  const missed = from === null ? 0 : Math.max(0, total.current - from);
  const said = useMemo(() => {
    const all = turns.flatMap((t) => t.entries.flatMap((e) => (e.kind === "person" && e.text && !e.by ? [e.text] : []))).reverse();
    return all.filter((s, i) => s !== all[i - 1]);
  }, [turns.length]); // eslint-disable-line react-hooks/exhaustive-deps
  const id = thread.id;

  useLayoutEffect(() => {
    if (!scroller.current || !column.current) return;
    const f = followEnd(scroller.current, column.current, still, (follows) => setFrom(follows ? null : total.current));
    follow.current = f;
    f.toEnd(true);
    setFrom(null);
    setFinding(false);
    setNaming(null);
    return () => { f.dispose(); follow.current = null; };
  }, [id]);
  // Back in a thread, one is where one was reading. New answers begin at the end.
  const was = useRef<string | null>(null);
  /** The first entry that came while nobody looked. The line above it stays until the thread is left. */
  const [fresh, setFresh] = useState<{ id: string; n: number } | null>(null);
  const loaded = useRef(-1);
  // Opening it makes it read, often before its words are here.
  const news = useRef({ id: "", unread: false });
  if (news.current.id !== id) news.current = { id, unread: thread.unread };
  if (mine?.ready) loaded.current = total.current - 1;
  useEffect(() => {
    const keep = () => { if (was.current === id) keepRead(id, loaded.current); };
    // With the window out of sight the line of news is let go, so what comes then was not read.
    const hide = () => document.hidden && keep();
    window.addEventListener("pagehide", keep);
    document.addEventListener("visibilitychange", hide);
    return () => { keep(); window.removeEventListener("pagehide", keep); document.removeEventListener("visibilitychange", hide); loaded.current = -1; };
  }, [id]);
  useLayoutEffect(() => {
    if (!mine?.ready || was.current === id) return;
    was.current = id;
    const read = news.current.unread ? readUpTo(id) : null;
    const next = read === null ? null : { id, n: read + 1 };
    setFresh(next && next.n < total.current ? next : null);
    const place = places.get(id);
    const box = scroller.current;
    const turn = place && !news.current.unread && column.current?.querySelector<HTMLElement>(`[data-turn="${place.turn}"]`);
    if (!box || !turn) return;
    follow.current?.release();
    const there = () => { box.scrollTop += turn.getBoundingClientRect().top - box.getBoundingClientRect().top + place.off; };
    there();
    requestAnimationFrame(there);
  }, [id, mine?.ready]);
  // A long answer that came meanwhile is read from its beginning. A short one fits, and then the end is the place.
  useLayoutEffect(() => {
    const box = scroller.current;
    const line = fresh?.id === id && column.current?.querySelector<HTMLElement>("[data-fresh]");
    if (!box || !line) return;
    const there = () => {
      const top = line.getBoundingClientRect().top;
      if (column.current!.getBoundingClientRect().bottom - top < box.clientHeight) return;
      follow.current?.release();
      box.scrollTop += top - box.getBoundingClientRect().top - 12;
    };
    there();
    requestAnimationFrame(there);
  }, [fresh, id]);
  // One look at the turns per pause in scrolling, only while the reader is away from the end.
  const noted = useRef(0);
  const note = () => {
    if (noted.current) return;
    noted.current = window.setTimeout(() => {
      noted.current = 0;
      const box = scroller.current;
      if (!box || was.current !== id) return;
      if (box.scrollHeight - box.scrollTop - box.clientHeight < 40) return void places.delete(id);
      const top = box.getBoundingClientRect().top;
      const turn = [...box.querySelectorAll<HTMLElement>("[data-turn]")].find((t) => t.getBoundingClientRect().bottom > top);
      if (turn) places.set(id, { turn: turn.dataset.turn!, off: top - turn.getBoundingClientRect().top });
    }, 180);
  };
  useEffect(() => () => { window.clearTimeout(noted.current); noted.current = 0; }, [id]);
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
  const name = useRef(thread.title);
  name.current = thread.title;
  const rename = () => {
    const title = naming?.trim();
    setNaming(null);
    if (title && title !== thread.title) void code.change(id, { title }).then((t) => codeStore.put(t), (e) => complain(e, "The name could not be saved."));
  };
  const leaveEnd = useCallback(() => follow.current?.release(), []);
  const show = useCallback((what: Shows) => setSide((was) => (was?.show === what ? null : { show: what, turn: null, path: null })), []);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "F2" && !covered(e.target)) { e.preventDefault(); return setNaming(name.current); }
      if (!(e.metaKey || e.ctrlKey) || e.altKey || e.shiftKey) return;
      if (e.key.toLowerCase() === "f" && !(e.target as Element).closest?.(".xterm")) {
        e.preventDefault();
        const bar = document.querySelector<HTMLInputElement>(".tm-code-seekbar input");
        return bar ? bar.select() : setFinding(true);
      }
      const what = { j: "terminal", e: "changes", p: "files" }[e.key.toLowerCase()] as "terminal" | "changes" | "files" | undefined;
      if (what) { e.preventDefault(); show(what); }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [show]);

  const now = useRef(thread);
  now.current = thread;
  useEffect(() => offerDeeds(() => {
    const t = now.current;
    const open = (what: Shows) => () => setSide({ show: what, turn: null, path: null });
    return [
      { id: "changes", label: "Show the changes", hint: `${MOD} E`, run: open("changes") },
      { id: "files", label: "Show the files", hint: `${MOD} P`, run: open("files") },
      { id: "terminal", label: "Show the terminal", hint: `${MOD} J`, run: open("terminal") },
      ...(t.pr ? [{ id: "pull", label: "Show the pull request", hint: "", run: open("pull") }] : []),
      { id: "find", label: "Find in this thread", hint: `${MOD} F`, run: () => setFinding(true) },
      { id: "rename", label: "Rename this thread", hint: "F2", run: () => setNaming(t.title) },
      { id: "model", label: "Change the engine or model", hint: "", run: () => writer.current?.pickEngine() },
      { id: "pin", label: t.pinned ? "Unpin this thread" : "Pin this thread", hint: "", run: () => void code.change(t.id, { pinned: !t.pinned }).then((n) => codeStore.put(n), (e) => complain(e, "That could not be saved.")) },
      ...(t.state === "working" || t.state === "asking" ? [{ id: "stop", label: "Stop the agent", hint: "", run: () => void code.stop(t.id).catch((e) => complain(e, "It could not be stopped.")) }] : []),
      { id: "done", label: t.done ? "Bring this thread back" : "Put this thread away", hint: "", run: () => void putAway(t).then(() => { if (!t.done) go("/code"); }) },
    ];
  }), []);

  const notes = useNotes(id);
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
  /** What is written goes with the notes on the changes. They stay when it did not go. */
  const sendAll = useCallback(async (said: Said, now: boolean) => {
    const mine = notesOf(id);
    if (!(await send({ ...said, text: withNotes(said.text, mine) }, now))) return false;
    setNotes(id, notesOf(id).filter((n) => !mine.includes(n)));
    return true;
  }, [id, send]);
  const change = useCallback((next: Partial<Setting>) => {
    keepChoice(next);
    return code.change(id, next).then((t) => codeStore.put(t), (e) => complain(e, "That could not be saved."));
  }, [id]);

  const does = useMemo<TurnDoes>(() => ({
    changes: (turn, path) => setSide({ show: "changes", turn, path: path ?? null }),
    undo: (turn) => void code.restore(id, turn, true).catch((e) => complain(e, "The files could not be brought back.")),
    back: (turn, by) => { const r = by.getBoundingClientRect(); setBack({ x: r.left, y: r.bottom + 6, turn }); },
    split: (turn) => void code.split(id, turn).then((t) => { codeStore.put(t); go(pathOf(t.id)); }, (e) => complain(e, "It could not be split off.")),
    again: (turn) => {
      const person = turn.entries.findLast((e) => e.kind === "person");
      // What a helper reported is in the engine's memory already.
      if (person?.by && !byBot(person.by)) void send({ text: "Go on." }, false);
      else if (person) void send({ text: person.text ?? "", files: (person.files as string[] | undefined) ?? [] }, false);
    },
    switchEngine: () => writer.current?.pickEngine(),
    build: () => void change({ mode: "free" }).then(() => send({ text: "Build it as planned." }, false)),
  }), [id, send, change]);

  const ask = useCallback((text: string) => void send({ text }, false), [send]);
  const toPreview = useCallback((url: string) => setSide({ show: "preview", turn: null, path: null, url }), []);
  const [runMenu, setRunMenu] = useState<{ right: number; y: number } | null>(null);
  const closeRun = useCallback(() => setRunMenu(null), []);
  const runs = useRuns(id, false);
  const running = runs?.terminals.filter((t) => t.alive && t.kind !== "shell") ?? [];
  const toPull = useCallback(() => setSide({ show: "pull", turn: null, path: null }), []);
  const openHere = useCallback((path: string | null, line?: number) => setSide({ show: "files", turn: null, path, line: line ? { n: line, at: Date.now() } : null }), []);
  // The agent names files the way they are called inside the project.
  const openFile = (e: MouseEvent) => {
    const href = (e.target as Element).closest?.("a.tm-md-link")?.getAttribute("href");
    if (!href || /^(https?:|www\.|file:|[/~])/i.test(href)) return;
    e.preventDefault();
    e.stopPropagation();
    const { path, line } = placeIn(decodeURIComponent(href));
    // Ctrl opens it in its own program.
    if (e.ctrlKey || e.metaKey) return openLinkedFile(`${thread.cwd}/${path}`);
    openHere(path, line);
  };
  const cuts = thread.cuts ?? [];
  const cutOf = (turn: number) => cuts.find(([a, b]) => a <= turn && turn <= b);
  // Taken back turns stand together as one line. Turns on the screen (tens) × times something was taken back (a few).
  const rows = useMemo(() => {
    const out: { turns: Turn[]; cut: boolean }[] = [];
    let was: readonly [number, number] | undefined;
    for (const t of turns) {
      const cut = cutOf(t.turn);
      if (cut && cut === was) out.at(-1)!.turns.push(t);
      else out.push({ turns: [t], cut: Boolean(cut) });
      was = cut;
    }
    return out;
  }, [turns, thread.cuts]); // eslint-disable-line react-hooks/exhaustive-deps
  const rewind = (turn: number, files: boolean) => void code.rewind(id, turn, files).then((said) => writer.current?.add(said.text, said.files), (e) => complain(e, "It could not be taken back."));
  const backItems = (turn: number): MenuItem[] => {
    const touched = turns.some((t) => t.turn >= turn && !cutOf(t.turn) && t.entries.some((e) => e.kind === "end" && Array.isArray(e.files) && (e.files as { theirs?: boolean }[]).some((f) => !f.theirs)));
    if (!touched) return [{ label: "Take the message back", run: () => rewind(turn, false) }];
    return [
      { label: "The message and the files", run: () => rewind(turn, true) },
      { label: "Only the message", run: () => rewind(turn, false) },
      { label: "Only the files", run: () => void code.restore(id, turn, false).catch((e) => complain(e, "The files could not be brought back.")) },
    ];
  };
  const steers = Boolean(thread.offers?.steer) && !thread.behind && !thread.doing;
  const plan = busy ? turns.at(-1)?.entries.findLast((e) => e.kind === "steps") : undefined;
  const live = useCode((s) => s.catalogs[`${thread.engine}|${thread.cwd}`]);
  const compacts = (thread.offers ?? live?.offers)?.compact && thread.turns > 0;
  const compact = useCallback(() => void code.compact(id).catch((e) => complain(e, "It could not be made shorter.")), [id]);
  const asks = thread.asks ?? [];
  const all = useCode((s) => s.threads);
  const helpers = useMemo(() => all.filter((t) => t.parent === id), [all, id]);
  const working = helpers.filter(atWork).length;
  const parent = thread.parent ? all.find((t) => t.id === thread.parent) : undefined;
  const heard = turns.findLast((t) => t.entries.some((e) => e.kind === "person" && e.engine) && !cutOf(t.turn))?.entries.findLast((e) => e.kind === "person" && e.engine)?.engine;
  const unqueue = (i: number) => void code.unqueue(id, i).then((said) => writer.current?.add(said.text, said.files), (e) => complain(e, "It was already sent."));
  return (
    <>
      <div className="tm-code-room" ref={room} data-side={side ? "" : undefined}>
        <header className="tm-page-head tm-code-head">
          <button type="button" className="tm-icon-btn tm-code-tolist" aria-label="Threads" data-tip="Threads" onClick={() => (side ? setSide(null) : go("/code"))}><ArrowLeft size={16} aria-hidden /></button>
          <div className="tm-code-head-words">
            {naming === null ? <h2 title={thread.title} onDoubleClick={() => setNaming(thread.title)}>{thread.title}</h2>
              : <input className="tm-code-name" aria-label="Name of this thread" value={naming} autoFocus onFocus={(e) => e.target.select()} onChange={(e) => setNaming(e.target.value)} onBlur={rename}
                onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); if (e.key === "Escape") { e.stopPropagation(); setNaming(null); } }} />}
            <p className="tm-tabular">{parent && <button type="button" className="tm-btn-text" onClick={() => go(pathOf(parent.id))}><CornerLeftUp size={12} aria-hidden /> {parent.title}</button>}{thread.branch ? <GitBranch size={12} aria-hidden /> : <Folder size={12} aria-hidden />}<span className="tm-mono">{thread.branch ?? fileName(thread.project)}</span>{thread.tokens > 0 && <span>{shortCount(thread.tokens)} tokens</span>}</p>
          </div>
          <div className="tm-code-head-do">
            <button type="button" className="tm-code-tab" aria-pressed={side?.show === "changes"} onClick={() => show("changes")} data-tip="Changes" data-keys={`${MOD} E`} data-testid="code-show-changes"><FileDiff size={15} strokeWidth={1.8} aria-hidden /><span>Changes</span><Count added={thread.added} removed={thread.removed} /></button>
            {thread.pr && <button type="button" className="tm-code-tab" aria-pressed={side?.show === "pull"} onClick={() => show("pull")} data-tip="Pull request" data-testid="code-show-pull"><GitPullRequestArrow size={15} strokeWidth={1.8} aria-hidden /><span>{/\/(\d+)$/.exec(thread.pr)?.[1] ? `#${/\/(\d+)$/.exec(thread.pr)![1]}` : "Pull request"}</span></button>}
            <button type="button" className="tm-code-tab" aria-pressed={side?.show === "files"} onClick={() => show("files")} data-tip="Files" data-keys={`${MOD} P`} data-testid="code-show-files"><FilesIcon size={15} strokeWidth={1.8} aria-hidden /><span>Files</span></button>
            {running.some((t) => t.ready_url) && <button type="button" className="tm-code-tab" aria-pressed={side?.show === "preview"} onClick={() => show("preview")} data-tip="Preview" data-testid="code-show-preview"><AppWindow size={15} strokeWidth={1.8} aria-hidden /><span>Preview</span></button>}
            <button type="button" className="tm-code-tab" aria-pressed={side?.show === "terminal"} onClick={() => show("terminal")} data-tip="Terminal" data-keys={`${MOD} J`} data-testid="code-show-terminal"><SquareTerminal size={15} strokeWidth={1.8} aria-hidden /><span>Terminal</span>{running.length > 0 && <i className="tm-code-runs" title={`Running: ${running.map((t) => t.action_name).join(", ")}`} />}</button>
            <button type="button" className="tm-icon-btn" aria-label="Run" data-tip="Run a command of the project" aria-expanded={runMenu !== null} onClick={(e) => { const r = e.currentTarget.getBoundingClientRect(); setRunMenu({ right: r.right, y: r.bottom + 6 }); }} data-testid="code-run"><Play size={15} strokeWidth={1.8} aria-hidden /></button>
            <button type="button" className="tm-icon-btn" aria-label="More" onClick={(e) => { const r = e.currentTarget.getBoundingClientRect(); setMenu({ x: r.right - 260, y: r.bottom + 6 }); }}><MoreHorizontal size={16} aria-hidden /></button>
          </div>
        </header>
        {finding && <FindBar column={column} scroller={scroller} turns={turns} more={mine?.from ? more : undefined} onLeave={leaveEnd} onClose={() => { setFinding(false); composerRef.current?.focus(); }} />}
        <div className="tm-code-scroll" ref={scroller} onScroll={note} tabIndex={-1} data-testid="code-scroll">
          <div className="tm-code-column" ref={column} onClickCapture={openFile} role="log" aria-label="Conversation" aria-busy={!mine?.ready}>
            {mine && mine.from > 0 && <button type="button" className="tm-btn-subtle tm-code-older" disabled={older} onClick={more}>{older ? "Reading…" : "Show earlier messages"}</button>}
            {rows.map((r, i) => r.cut ? <Cut key={r.turns[0]!.turn} thread={thread} turns={r.turns} does={does} last={i === rows.length - 1} /> : <TurnView key={r.turns[0]!.turn} thread={thread} turn={r.turns[0]!} last={i === rows.length - 1} does={does} fresh={fresh?.id === id && holds(r.turns[0]!, fresh.n) ? fresh.n : undefined} />)}
          </div>
        </div>
        <Quote column={column} onQuote={(words) => writer.current?.quote(words)} />
        <div className="tm-code-dock">
          {from !== null && turns.length > 0 && <button type="button" className="tm-code-toend" data-new={missed > 0 || undefined} onClick={() => follow.current?.toEnd()} data-testid="code-toend"><ArrowDown size={14} strokeWidth={2} aria-hidden />{missed > 0 ? `${missed} new ${missed === 1 ? "step" : "steps"}` : "To the end"}</button>}
          {plan && <Plan key={plan.n} entry={plan} live />}
          {thread.doing && <p className="tm-code-behind" role="status">{thread.doing}…</p>}
          {asks.map((ask) => <AskCard key={ask.id} thread={id} ask={ask} who={providerName(thread.engine)} />)}
          {helpers.flatMap((h) => (h.asks ?? []).map((ask) => <AskCard key={ask.id} thread={h.id} ask={ask} who={`The helper “${h.title}”`} />))}
          {!busy && thread.state === "idle" && working > 0 && <p className="tm-code-behind" role="status">{working === 1 ? "A helper is" : `${working} helpers are`} still at work. It goes on when they report.</p>}
          {[thread, ...helpers].flatMap((t) => (t.admin ?? []).map((ask) => <AdminCard key={`${ask.id}/${ask.tries_left}`} ask={ask} />))}
          {!busy && heard && heard !== thread.engine && <p className="tm-code-behind" role="status" data-testid="code-newcomer">{providerName(thread.engine)} begins anew with your next message. It is told what was said here, and sees the files as they are.</p>}
          {thread.behind && <p className="tm-code-behind" role="status" data-testid="code-behind">Waits until “{thread.behind}” is done, because both work in {fileName(thread.cwd)}. A thread on a branch of its own does not have to wait.</p>}
          <Compose ref={writer} draftKey={id} root={thread.cwd} project={thread.project} engines={engines} setting={thread} onSetting={(next) => void change(next)} busy={busy} asking={asks.length + (thread.admin?.length ?? 0) > 0}
            steers={steers} compacts={compacts && !busy ? compact : undefined} meter={<Memory thread={thread} can={Boolean(compacts) && !busy} onCompact={compact} />}
            placeholder={busy && steers ? "Say something. It reads this while it works." : busy ? "Say what comes next. It waits its turn." : thread.mode === "plan" ? "Ask, or plan the next step" : "What next?"} onSend={sendAll} notes={notes.length} inputRef={composerRef} said={said} onEdit={thread.queue.length && !thread.queue.at(-1)!.by ? () => unqueue(thread.queue.length - 1) : undefined}
            onStop={() => void code.stop(id).catch((e) => complain(e, "It could not be stopped."))}
            above={<>{notes.length > 0 && (
              <div className="tm-code-notes" data-testid="code-notes">
                <button type="button" className="tm-btn-text" onClick={() => setSide(notes[0]!.page ? { show: "preview", turn: null, path: null, url: notes[0]!.page.url } : { show: "changes", turn: side?.turn ?? null, path: notes.find((n) => !n.page)?.path ?? null })}>{notes.length} {notes.length === 1 ? "note goes" : "notes go"} along</button>
                <span className="tm-mono">{notes.map((n) => placeOf({ ...n, path: fileName(n.path) })).join(", ")}</span>
                <button type="button" className="tm-icon-btn" aria-label="Take all notes back" onClick={() => { const were = notes; setNotes(id, []); store.pushNotice("The notes are gone.", "info", { label: "Undo", run: () => setNotes(id, [...were, ...notesOf(id)]) }); }}><X size={13} aria-hidden /></button>
              </div>
            )}{thread.queue.length > 0 && (
              <ol className="tm-code-queue" aria-label="Waiting messages">
                {thread.queue.map((q, i) => q.by && q.by !== thread.parent && !byBot(q.by) ? <li key={`${i}${q.by}`}><span>{q.by === "taskmaster" ? "Taskmaster has the outcome" : `${all.find((t) => t.id === q.by)?.title ?? "A helper"} has reported`}</span><button type="button" className="tm-btn-text" onClick={() => void code.unqueue(id, i).catch((e) => complain(e, "It was already read."))}>Leave it out</button></li> : <li key={`${i}${q.text}`}><span>{q.text || (q.files ?? []).map(fileName).join(", ")}</span>{busy && steers && <button type="button" className="tm-btn-text" onClick={() => void code.unqueue(id, i).then((q) => send(q, true), (e) => complain(e, "It was already sent."))}>Tell it now</button>}{i > 0 && !thread.queue[i - 1]!.by && <button type="button" className="tm-icon-btn" aria-label={`Move up: ${q.text}`} data-tip="Before the one above" onClick={() => void code.arrange(id, i, i - 1, q.text).catch((e) => complain(e, "It was already sent."))}><ArrowUp size={13} aria-hidden /></button>}<button type="button" className="tm-btn-text" onClick={() => unqueue(i)}>Take back</button></li>)}
                {!busy && thread.queue[0]!.by ? <li className="is-do"><button type="button" className="tm-btn-text" onClick={() => void send({ text: "Go on." }, false)}>Go on with it</button></li> : !busy && <li className="is-do"><button type="button" className="tm-btn-text" onClick={() => void code.unqueue(id, 0).then((q) => send(q, false), (e) => complain(e, "It was already sent."))}>Send the first one</button></li>}
              </ol>
            )}</>} />
          <Left key={thread.engine} thread={thread} />
        </div>
      </div>
      {side && (
        <aside className="tm-code-side" ref={panel} style={width ? { width: `${width}px` } : undefined} aria-label={TITLES[side.show]} data-testid="code-side">
          <Edge of={panel} width={width} onWidth={setWidth} />
          {side.show === "files" ? <Files thread={thread} open={side.path === null ? null : { path: side.path, line: side.line ?? null }} onOpen={openHere} onClose={() => setSide(null)} />
            : side.show === "preview" ? <Preview key={id} thread={thread} url={side.url ?? null} onDone={() => composerRef.current?.focus()} onClose={() => setSide(null)} />
            : side.show === "pull" ? <Pull key={id} thread={thread} onAsk={ask} onOpen={openHere} onClose={() => setSide(null)} /> : <>
          <header className="tm-page-head tm-code-side-head">
            <h3>{TITLES[side.show]}</h3>
            <button type="button" className="tm-icon-btn" aria-label="Close" onClick={() => setSide(null)}><X size={16} aria-hidden /></button>
          </header>
          {side.show === "changes"
            ? <Changes key={id} thread={thread} want={side as Want} onOpen={openHere} onAsk={ask} onPull={toPull} />
            : <Suspense fallback={null}><Term key={id} thread={thread} want={side.terminal ?? null} onOpen={openHere} onPreview={toPreview} /></Suspense>}
          </>}
        </aside>
      )}
      {runMenu && <RunMenu id={id} at={runMenu} onRun={(t) => setSide({ show: "terminal", turn: null, path: null, terminal: { id: t.id } })} onClose={closeRun} />}
      <PathMenu cwd={thread.cwd} onOpen={openHere} />
      {putOff && <Menu at={putOff} title="Put off until" onClose={() => setPutOff(null)} items={snoozeItems(thread)}><p className="tm-code-menu-says">A question or an error brings it back sooner.</p></Menu>}
      {back && <Menu at={back} title="How far to go back" onClose={() => setBack(null)} items={backItems(back.turn)} />}
      {menu && <Menu at={menu} title={thread.title} onClose={() => setMenu(null)} items={[
        { label: thread.pinned ? "Unpin" : "Pin to the top", run: () => void code.change(id, { pinned: !thread.pinned }).then((t) => codeStore.put(t)) },
        { label: "Rename", keys: "F2", run: () => setNaming(thread.title) },
        { label: "Find in this thread", keys: `${MOD} F`, run: () => setFinding(true) },
        ...(thread.done ? [] : [thread.sleeps ? { label: "Wake it now", run: () => void snooze(thread, null) } : { label: "Put off until…", run: () => setPutOff(menu) }]),
        { label: thread.done ? "Bring back" : "Done, put away", run: () => void putAway(thread).then(() => { if (!thread.done) go("/code"); }) },
        ...(editor ? [{ label: `Open the folder in ${editor}`, run: () => openInEditor(thread.cwd) }] : []),
        { label: "Copy the folder’s path", run: () => void navigator.clipboard?.writeText(thread.cwd).then(() => store.pushNotice("Copied.")) },
        ...(thread.branch ? [{ label: "Copy the branch’s name", run: () => void navigator.clipboard?.writeText(thread.branch!).then(() => store.pushNotice("Copied.")) }] : []),
      ]} />}
    </>
  );
}

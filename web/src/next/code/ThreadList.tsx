import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronRight, FolderPlus, GitPullRequestArrow, Pin, Plus, Search, X } from "lucide-react";
import { isMac } from "../../desktop";
import { useMarker, useShuffle } from "../motion/move";
import { formatPosted } from "../store/humanize";
import { store } from "../store/clientStore";
import { go } from "../store/router";
import { code, type CodeThread, type Project } from "./codeApi";
import { codeStore, complain, useCode } from "./codeStore";
import { atWork } from "./Helpers";
import { Menu } from "./Menu";
import { snooze, snoozeItems } from "./snooze";
import { wakeWords } from "./snoozeTimes";
import { Count } from "./TurnView";
import { providerName } from "../../providers/logos";

const KEY = isMac ? "Meta" : "Control";
const pathOf = (id: string) => `/code/${encodeURIComponent(id)}`;

const STATE: Record<string, string> = { working: "Working", asking: "Waits for you", failed: "Did not finish", stopped: "Stopped" };

const PULL = { open: "Has a pull request", going: "Checks run", ok: "Checks passed", bad: "Checks failed", merged: "Merged", closed: "Closed" };
/** What one wants to know without opening it is said in words, not only in a colour. */
const SHOWN = new Set(["bad", "merged"]);

/** Pinned ones first, then by when something last happened. In the same second, the one heard of last stays first. */
export function sorted(threads: CodeThread[]): CodeThread[] {
  return [...threads].sort((a, b) => Number(b.pinned) - Number(a.pinned) || (a.changed < b.changed ? 1 : a.changed > b.changed ? -1 : 0));
}

/** Threads that agents asked for stand under the thread that asked. Without it they stand for themselves. */
export function family(threads: CodeThread[]): { top: CodeThread[]; under: Map<string, CodeThread[]> } {
  const ids = new Set(threads.map((t) => t.id));
  const under = new Map<string, CodeThread[]>();
  const top: CodeThread[] = [];
  for (const t of threads) {
    if (t.parent && ids.has(t.parent)) under.set(t.parent, [...(under.get(t.parent) ?? []), t]);
    else top.push(t);
  }
  for (const all of under.values()) all.sort((a, b) => (a.made < b.made ? -1 : 1));
  return { top, under };
}

/** Every open thread, from the top of the list to its end. */
export const inOrder = (projects: Project[], threads: CodeThread[]) => projects.flatMap((p) => sorted(family(threads).top.filter((t) => t.project === p.path && !t.done && !t.sleeps)));

/** Put several away in one go, with one way back. */
export async function putAwayAll(threads: CodeThread[]) {
  if (threads.length < 2) return threads[0] && putAway(threads[0]);
  const went = (await Promise.all(threads.map((t) => code.change(t.id, { done: true }).then((n) => { codeStore.put(n); return n; }, () => null)))).filter((t) => t !== null);
  if (went.length < threads.length) store.pushNotice(`${threads.length - went.length} could not be put away.`, "error");
  if (went.length) store.pushNotice(`${went.length} threads are put away.`, "info", { label: "Undo", run: () => went.forEach((t) => void putAway(t, false)) });
}

/** Put a thread away, or bring it back. A slip is one press away from being undone. */
export function putAway(thread: CodeThread, done = !thread.done): Promise<void> {
  return code.change(thread.id, { done }).then((t) => {
    codeStore.put(t);
    if (done) store.pushNotice(`“${t.title}” is put away.`, "info", { label: "Undo", run: () => void putAway(t, false) });
  }, (e) => complain(e, "That could not be saved."));
}

const Row = memo(function Row({ thread, current, nr, helpers = 0, onMenu, onSweep }: { thread: CodeThread; current: boolean; nr?: number; /** How many work for it now. */ helpers?: number; /** The check was pressed, and may be drawn over others. */ onSweep: (e: React.PointerEvent, thread: CodeThread) => void; onMenu: (thread: CodeThread, x: number, y: number) => void }) {
  const word = thread.sleeps ? `Until ${wakeWords(thread.sleeps)}` : thread.behind ? "Waits its turn" : thread.admin?.length ? "Waits for you" : STATE[thread.state] ?? (helpers ? `${helpers} ${helpers === 1 ? "helper" : "helpers"} at work` : undefined);
  return (
    <div className="tm-code-row" data-state={thread.admin?.length ? "asking" : thread.state} data-under={thread.parent ? "" : undefined} data-unread={thread.unread && !current ? "" : undefined} data-id={thread.id}>
      <button type="button" aria-current={current ? "page" : undefined} onClick={() => go(pathOf(thread.id))} onContextMenu={(e) => { e.preventDefault(); onMenu(thread, e.clientX, e.clientY); }} data-testid={`code-thread-${thread.id}`}>
        <i className="tm-code-dot" aria-hidden />
        <span className="tm-code-row-title">{thread.title}</span>
        <span className="tm-code-row-sub tm-tabular">
          {word ? <em>{word}</em> : formatPosted(Date.parse(thread.changed))}
          {thread.unread && !current && <span className="sr-only">New answer</span>}
          {thread.pr && <span className="tm-code-row-pr" data-mark={thread.pr_mark}><GitPullRequestArrow size={11} aria-hidden /><span className={thread.pr_mark && SHOWN.has(thread.pr_mark) ? undefined : "sr-only"}>{PULL[thread.pr_mark ?? "open"]}</span></span>}
          {thread.runs && <span className="tm-code-row-runs"><i aria-hidden /><span className="sr-only">A command runs here</span></span>}
          <Count added={thread.added} removed={thread.removed} />
        </span>
        {nr ? <kbd className="tm-code-nr">{nr}</kbd> : thread.pinned && <Pin size={11} className="tm-code-pinned" aria-label="Pinned" />}
      </button>
      <button type="button" className="tm-code-row-done" aria-label={thread.done ? `Bring back ${thread.title}` : `Put away ${thread.title}`} data-tip={thread.done ? "Bring back" : "Done, put away"} onPointerDown={(e) => !thread.done && onSweep(e, thread)} onClick={(e) => { if (e.detail === 0 || thread.done) void putAway(thread); }}><Check size={13} strokeWidth={2.2} aria-hidden /></button>
    </div>
  );
});

function Group({ project, threads, current, nrs, onMenu, onSweep, onNew }: { onSweep: (e: React.PointerEvent, thread: CodeThread) => void; project: Project; threads: CodeThread[]; current: string | null; nrs: Map<string, number> | null; onMenu: (t: CodeThread, x: number, y: number) => void; onNew: () => void }) {
  const rows = useRef<HTMLDivElement>(null);
  const [away, setAway] = useState(false);
  const [dreams, setDreams] = useState(false);
  const { open, asleep, done, under } = useMemo(() => {
    const { top, under } = family(threads);
    return { open: sorted(top.filter((t) => !t.done && !t.sleeps)), asleep: top.filter((t) => !t.done && t.sleeps).sort((a, b) => a.sleeps! - b.sleeps!), done: sorted(top.filter((t) => t.done)), under };
  }, [threads]);
  const here = (t: CodeThread) => t.id === current || Boolean(under.get(t.id)?.some((h) => h.id === current));
  // Helpers are shown while they work, and all of them where the person is.
  const shown = [...open, ...(dreams ? asleep : asleep.filter(here)), ...(away ? done : done.filter(here))].flatMap((t) => [t, ...(under.get(t.id)?.filter((h) => here(t) || atWork(h)) ?? [])]);
  useShuffle(rows, shown.map((t) => t.id).join(), { from: [0, 0], out: { transform: "translateX(-30px) scale(0.95)", opacity: 0 } });
  return (
    <section className="tm-code-group" aria-label={project.name}>
      <header title={project.path}>
        <h2>{project.name}</h2>
        {project.branch && <small className="tm-mono">{project.branch}</small>}
        <button type="button" className="tm-icon-btn" aria-label={`New thread in ${project.name}`} data-tip="New thread" onClick={onNew}><Plus size={14} aria-hidden /></button>
      </header>
      <div ref={rows} className="tm-code-rows">{shown.map((t) => <Row key={t.id} thread={t} current={t.id === current} nr={nrs?.get(t.id)} helpers={under.get(t.id)?.filter(atWork).length} onMenu={onMenu} onSweep={onSweep} />)}</div>
      {asleep.length > 0 && <button type="button" className="tm-code-away" aria-expanded={dreams} onClick={() => setDreams(!dreams)}><ChevronRight size={12} className="tm-code-turnable" aria-hidden /> {asleep.length} for later</button>}
      {done.length > 0 && <button type="button" className="tm-code-away" aria-expanded={away} onClick={() => setAway(!away)}><ChevronRight size={12} className="tm-code-turnable" aria-hidden /> {done.length} put away</button>}
    </section>
  );
}

export function ThreadList({ current, onNew, onAddProject, back }: { current: string | null; onNew: (project?: string) => void; onAddProject: () => void; back: React.ReactNode }) {
  const projects = useCode((s) => s.projects);
  const threads = useCode((s) => s.threads);
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<{ q: string; hits: { id: string; title: string; n: number; near: string }[] } | null>(null);
  const [menu, setMenu] = useState<{ thread: CodeThread; x: number; y: number } | null>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [sure, setSure] = useState<{ thread: CodeThread; why: string; at: { x: number; y: number } } | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const mark = useRef<HTMLDivElement>(null);
  const peek = usePeek(box, threads);
  const groups = useMemo(() => {
    const by = new Map<string, CodeThread[]>();
    for (const t of threads) by.set(t.project, [...(by.get(t.project) ?? []), t]);
    return projects.map((p) => ({ project: p, threads: by.get(p.path) ?? [] }));
  }, [projects, threads]);
  useMarker(box, mark, `${current}/${query}/${threads.map((t) => t.id + t.done + t.pinned).join()}`);

  // Ctrl held for a moment shows which number opens which thread.
  const [held, setHeld] = useState(false);
  useEffect(() => {
    let timer = 0;
    const off = () => { window.clearTimeout(timer); setHeld(false); };
    const down = (e: KeyboardEvent) => {
      if (e.repeat && e.key === KEY) return;
      off();
      if (e.key === KEY) timer = window.setTimeout(() => setHeld(true), 350);
    };
    window.addEventListener("keydown", down);
    window.addEventListener("keyup", off);
    window.addEventListener("blur", off);
    return () => { off(); window.removeEventListener("keydown", down); window.removeEventListener("keyup", off); window.removeEventListener("blur", off); };
  }, []);
  const nrs = useMemo(() => (held ? new Map(inOrder(projects, threads).slice(0, 9).map((t, i) => [t.id, i + 1])) : null), [held, projects, threads]);

  const asked = query.trim();
  useEffect(() => {
    if (asked.length < 2) return setFound(null);
    let live = true;
    const timer = window.setTimeout(() => code.search(asked).then((hits) => live && setFound({ q: asked, hits }), () => live && setFound({ q: asked, hits: [] })), 160);
    return () => { live = false; window.clearTimeout(timer); };
  }, [asked]);

  const onMenu = useCallback((thread: CodeThread, x: number, y: number) => setMenu({ thread, x, y }), []);
  // Pressed on one check and drawn over others, they are all put away when it is let go. Each move looks at one place.
  const sweep = useRef<Map<string, CodeThread> | null>(null);
  const onSweep = useCallback((e: React.PointerEvent, first: CodeThread) => {
    if (e.button) return;
    e.preventDefault();
    const all = new Map([[first.id, first]]);
    sweep.current = all;
    const mark = (id: string, on: boolean) => box.current?.querySelector(`.tm-code-row[data-id="${CSS.escape(id)}"]`)?.toggleAttribute("data-swept", on);
    mark(first.id, true);
    const move = (at: PointerEvent) => {
      const id = document.elementFromPoint(at.clientX, at.clientY)?.closest<HTMLElement>(".tm-code-row")?.dataset.id;
      const thread = id && !all.has(id) ? codeStore.get().threads.find((t) => t.id === id) : null;
      if (!thread || thread.done || thread.parent) return;
      all.set(thread.id, thread);
      mark(thread.id, true);
    };
    const end = (at: Event) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", end);
      window.removeEventListener("pointercancel", end);
      window.removeEventListener("keydown", stop, true);
      sweep.current = null;
      for (const id of all.keys()) mark(id, false);
      // Let go beside the list, or somewhere else than where one press began: no.
      const over = at instanceof PointerEvent && document.elementFromPoint(at.clientX, at.clientY);
      if (at.type === "pointerup" && over && box.current?.contains(over) && (all.size > 1 || over.closest(".tm-code-row-done"))) void putAwayAll([...all.values()]);
    };
    const stop = (k: KeyboardEvent) => { if (k.key === "Escape") { k.stopPropagation(); end(k); } };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", end);
    window.addEventListener("pointercancel", end);
    window.addEventListener("keydown", stop, true);
  }, []);
  const [resting, setResting] = useState(false);
  const closeMenu = useCallback(() => { setMenu(null); setRenaming(null); setResting(false); }, []);
  const closeSure = useCallback(() => setSure(null), []);
  const change = (id: string, what: Parameters<typeof code.change>[1]) => void code.change(id, what).then((t) => codeStore.put(t), (e) => complain(e, "That could not be saved."));
  const remove = (thread: CodeThread, at: { x: number; y: number }, really = false) => code.remove(thread.id, really).then(() => { if (current === thread.id) go("/code"); }, (e: Error) => (really ? complain(e, "It could not be deleted.") : setSure({ thread, why: e.message, at })));
  const inTitles = asked.length >= 2 ? threads.filter((t) => t.title.toLowerCase().includes(asked.toLowerCase())) : [];

  return (
    <nav className="tm-code-list" aria-label="Coding threads" ref={box}>
      <div ref={mark} className="tm-flow-mark" aria-hidden><i /></div>
      <div className="tm-page-head tm-code-list-head">{back}<h1>Code</h1><button type="button" className="tm-icon-btn" aria-label="Add a project" data-tip="Add a project" onClick={onAddProject} data-testid="code-add-project"><FolderPlus size={16} strokeWidth={1.7} aria-hidden /></button></div>
      <button type="button" className="tm-code-new" aria-current={current === null ? "page" : undefined} onClick={() => onNew()} data-keys="Alt N" data-testid="code-new"><Plus size={15} strokeWidth={2} aria-hidden /> New thread</button>
      <label className="tm-code-find"><Search size={14} aria-hidden /><input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Find in threads" aria-label="Find in threads" onKeyDown={(e) => { if (e.key === "Escape" && query) { e.stopPropagation(); setQuery(""); } }} />{query && <button type="button" aria-label="Clear" onClick={() => setQuery("")}><X size={13} aria-hidden /></button>}</label>
      <div className="tm-code-groups">
        {asked.length >= 2 ? (
          <div className="tm-code-hits">
            {[...inTitles.map((t) => ({ id: t.id, title: t.title, near: "" })), ...(found?.hits.filter((h) => !inTitles.some((t) => t.id === h.id)) ?? [])].map((h) => (
              <button key={h.id} type="button" onClick={() => go(pathOf(h.id))}><b>{h.title}</b>{h.near && <small>{h.near}</small>}</button>
            ))}
            {found?.q === asked && !found.hits.length && !inTitles.length && <p className="tm-code-quiet">Nobody said “{asked}” here.</p>}
          </div>
        ) : groups.map((g) => <Group key={g.project.path} project={g.project} threads={g.threads} current={current} nrs={nrs} onMenu={onMenu} onSweep={onSweep} onNew={() => onNew(g.project.path)} />)}
      </div>
      {peek && !menu && !sure && <Peek thread={peek.thread} at={peek.at} />}
      {menu && resting && <Menu at={menu} title="Put off until" items={snoozeItems(menu.thread)} onClose={closeMenu}><p className="tm-code-menu-says">A question or an error brings it back sooner.</p></Menu>}
      {menu && renaming === null && !resting && (
        <Menu at={menu} title={menu.thread.title} onClose={() => { if (renaming === null) setMenu(null); }} items={[
          { label: menu.thread.pinned ? "Unpin" : "Pin to the top", run: () => change(menu.thread.id, { pinned: !menu.thread.pinned }) },
          { label: "Rename", run: () => { setMenu(menu); setRenaming(menu.thread.title); } },
          ...(menu.thread.done ? [] : [menu.thread.sleeps ? { label: "Wake it now", run: () => void snooze(menu.thread, null) } : { label: "Put off until…", run: () => { setMenu(menu); setResting(true); } }]),
          { label: menu.thread.done ? "Bring back" : "Done, put away", run: () => void putAway(menu.thread) },
          { label: "Mark as unread", run: () => change(menu.thread.id, { unread: true }) },
          { label: "Delete", danger: true, run: () => void remove(menu.thread, menu) },
        ]} />
      )}
      {menu && renaming !== null && (
        <Menu at={menu} title="Rename" items={[]} onClose={closeMenu}>
          <form className="tm-menu-panel" onSubmit={(e) => { e.preventDefault(); if (renaming.trim()) change(menu.thread.id, { title: renaming.trim() }); closeMenu(); }}>
            <input className="tm-input" aria-label="Name" value={renaming} onChange={(e) => setRenaming(e.target.value)} onFocus={(e) => e.target.select()} />
            <div className="tm-menu-panel-foot"><button type="submit" className="tm-btn-accent">Save</button></div>
          </form>
        </Menu>
      )}
      {sure && (
        <Menu at={sure.at} title="Delete" onClose={closeSure} items={[{ label: "Delete it anyway", danger: true, run: () => void remove(sure.thread, sure.at, true) }, { label: "Keep it", run: () => undefined }]}>
          <p className="tm-menu-confirm">{sure.why}</p>
        </Menu>
      )}
    </nav>
  );
}

/** The row the pointer rests on. One listener for the whole list. */
function usePeek(box: React.RefObject<HTMLElement | null>, threads: CodeThread[]) {
  const [on, setOn] = useState<{ id: string; at: { x: number; y: number } } | null>(null);
  useEffect(() => {
    const el = box.current;
    if (!el || !matchMedia("(hover: hover)").matches) return;
    let timer = 0;
    let now: string | null = null;
    let open = false;
    const off = () => { window.clearTimeout(timer); now = null; if (open) { open = false; setOn(null); } };
    const over = (e: PointerEvent) => {
      if (e.pointerType === "touch" || e.buttons) return off();
      const row = (e.target as Element).closest<HTMLElement>(".tm-code-row");
      if (!row) return off();
      const id = row.dataset.id!;
      if (id === now) return;
      now = id;
      window.clearTimeout(timer);
      // Once one is open, the next follows at once.
      timer = window.setTimeout(() => {
        if (!row.isConnected) return;
        const r = row.getBoundingClientRect();
        open = true;
        setOn({ id, at: { x: el.getBoundingClientRect().right + 8, y: r.top } });
      }, open ? 60 : 550);
    };
    el.addEventListener("pointerover", over);
    el.addEventListener("pointerleave", off);
    el.addEventListener("pointerdown", off);
    el.addEventListener("wheel", off, { passive: true });
    window.addEventListener("keydown", off);
    return () => { window.clearTimeout(timer); el.removeEventListener("pointerover", over); el.removeEventListener("pointerleave", off); el.removeEventListener("pointerdown", off); el.removeEventListener("wheel", off); window.removeEventListener("keydown", off); };
  }, [box]);
  const thread = on && threads.find((t) => t.id === on.id);
  return thread ? { thread, at: on.at } : null;
}

/** What a thread is about and where it stands, without opening it. */
function Peek({ thread: t, at }: { thread: CodeThread; at: { x: number; y: number } }) {
  const card = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = card.current;
    if (el) el.style.top = `${Math.max(10, Math.min(at.y, window.innerHeight - el.offsetHeight - 10))}px`;
  });
  return createPortal(
    <div ref={card} className="tm-code-peek" style={{ left: at.x, top: at.y }} aria-hidden data-testid="code-peek">
      <b>{t.title}</b>
      {t.last && <p>{t.last}</p>}
      <dl>
        <dt>Engine</dt><dd>{providerName(t.engine)}{t.model ? `, ${t.model}` : ""}</dd>
        <dt>{t.branch ? "Branch" : "Works in"}</dt><dd>{t.branch ? <span className="tm-mono">{t.branch}</span> : "the project itself"}</dd>
        <dt>Messages</dt><dd className="tm-tabular">{t.turns}{t.queue.length > 0 && `, ${t.queue.length} waiting`}</dd>
      </dl>
    </div>, document.body);
}

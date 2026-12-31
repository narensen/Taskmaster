import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Check, ChevronRight, FolderPlus, Pin, Plus, Search, X } from "lucide-react";
import { useMarker, useShuffle } from "../motion/move";
import { formatPosted } from "../store/humanize";
import { go } from "../store/router";
import { code, type CodeThread, type Project } from "./codeApi";
import { codeStore, complain, useCode } from "./codeStore";
import { Menu } from "./Menu";
import { Count } from "./TurnView";

const pathOf = (id: string) => `/code/${encodeURIComponent(id)}`;

const STATE: Record<string, string> = { working: "Working", asking: "Waits for you", failed: "Did not finish", stopped: "Stopped" };

/** Pinned ones first, then by when something last happened. */
export function sorted(threads: CodeThread[]): CodeThread[] {
  return [...threads].sort((a, b) => Number(b.pinned) - Number(a.pinned) || (a.changed < b.changed ? 1 : -1));
}

const Row = memo(function Row({ thread, current, onMenu }: { thread: CodeThread; current: boolean; onMenu: (thread: CodeThread, x: number, y: number) => void }) {
  const word = thread.behind ? "Waits its turn" : STATE[thread.state];
  return (
    <div className="tm-code-row" data-state={thread.state} data-unread={thread.unread && !current ? "" : undefined}>
      <button type="button" aria-current={current ? "page" : undefined} onClick={() => go(pathOf(thread.id))} onContextMenu={(e) => { e.preventDefault(); onMenu(thread, e.clientX, e.clientY); }} data-testid={`code-thread-${thread.id}`}>
        <i className="tm-code-dot" aria-hidden />
        <span className="tm-code-row-title">{thread.title}</span>
        <span className="tm-code-row-sub tm-tabular">
          {word ? <em>{word}</em> : formatPosted(Date.parse(thread.changed))}
          {thread.unread && !current && <span className="sr-only">New answer</span>}
          <Count added={thread.added} removed={thread.removed} />
        </span>
        {thread.pinned && <Pin size={11} className="tm-code-pinned" aria-label="Pinned" />}
      </button>
      <button type="button" className="tm-code-row-done" aria-label={thread.done ? `Bring back ${thread.title}` : `Put away ${thread.title}`} data-tip={thread.done ? "Bring back" : "Done, put away"} onClick={() => code.change(thread.id, { done: !thread.done }).then((t) => codeStore.put(t), (e) => complain(e, "That could not be saved."))}><Check size={13} strokeWidth={2.2} aria-hidden /></button>
    </div>
  );
});

function Group({ project, threads, current, onMenu, onNew }: { project: Project; threads: CodeThread[]; current: string | null; onMenu: (t: CodeThread, x: number, y: number) => void; onNew: () => void }) {
  const rows = useRef<HTMLDivElement>(null);
  const [away, setAway] = useState(false);
  const { open, done } = useMemo(() => ({ open: sorted(threads.filter((t) => !t.done)), done: sorted(threads.filter((t) => t.done)) }), [threads]);
  const shown = away ? [...open, ...done] : [...open, ...done.filter((t) => t.id === current)];
  useShuffle(rows, shown.map((t) => t.id).join(), { from: [0, 0], out: { transform: "translateX(-30px) scale(0.95)", opacity: 0 } });
  return (
    <section className="tm-code-group" aria-label={project.name}>
      <header title={project.path}>
        <h2>{project.name}</h2>
        {project.branch && <small className="tm-mono">{project.branch}</small>}
        <button type="button" className="tm-icon-btn" aria-label={`New thread in ${project.name}`} data-tip="New thread" onClick={onNew}><Plus size={14} aria-hidden /></button>
      </header>
      <div ref={rows} className="tm-code-rows">{shown.map((t) => <Row key={t.id} thread={t} current={t.id === current} onMenu={onMenu} />)}</div>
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
  const groups = useMemo(() => {
    const by = new Map<string, CodeThread[]>();
    for (const t of threads) by.set(t.project, [...(by.get(t.project) ?? []), t]);
    return projects.map((p) => ({ project: p, threads: by.get(p.path) ?? [] }));
  }, [projects, threads]);
  useMarker(box, mark, `${current}/${query}/${threads.map((t) => t.id + t.done + t.pinned).join()}`);

  const asked = query.trim();
  useEffect(() => {
    if (asked.length < 2) return setFound(null);
    let live = true;
    const timer = window.setTimeout(() => code.search(asked).then((hits) => live && setFound({ q: asked, hits }), () => live && setFound({ q: asked, hits: [] })), 160);
    return () => { live = false; window.clearTimeout(timer); };
  }, [asked]);

  const onMenu = useCallback((thread: CodeThread, x: number, y: number) => setMenu({ thread, x, y }), []);
  const closeMenu = useCallback(() => { setMenu(null); setRenaming(null); }, []);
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
        ) : groups.map((g) => <Group key={g.project.path} project={g.project} threads={g.threads} current={current} onMenu={onMenu} onNew={() => onNew(g.project.path)} />)}
      </div>
      {menu && renaming === null && (
        <Menu at={menu} title={menu.thread.title} onClose={() => { if (renaming === null) setMenu(null); }} items={[
          { label: menu.thread.pinned ? "Unpin" : "Pin to the top", run: () => change(menu.thread.id, { pinned: !menu.thread.pinned }) },
          { label: "Rename", run: () => { setMenu(menu); setRenaming(menu.thread.title); } },
          { label: menu.thread.done ? "Bring back" : "Done, put away", run: () => change(menu.thread.id, { done: !menu.thread.done }) },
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

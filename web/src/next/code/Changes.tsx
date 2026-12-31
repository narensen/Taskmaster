import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ChevronRight, Circle, CircleCheck, Columns2, ExternalLink, ListTree, SlidersHorizontal } from "lucide-react";
import { formatPosted } from "../store/humanize";
import { Select, type Choice } from "../ui/Select";
import { code, type CodeThread, type CommitLine, type Diffed, type Scope, type Touched } from "./codeApi";
import { says } from "./codeStore";
import { Copy } from "./Copy";
import { DiffLines, type Look, type Noting } from "./DiffLines";
import { Menu } from "./Menu";
import { setNotes, notesOf, useNotes, type Note } from "./notes";
import { markOf, setSeen, useSeen } from "./seen";
import { Ship } from "./Ship";
import { byFile } from "./threadLog";
import { Count, fileName } from "./TurnView";

/** Files that open by themselves. More than this and the person picks. */
const OPEN = 6;
const LONG = 400;
/** The whole file. */
const WHOLE = 100_000;
const LOOK = "taskmaster.code.look.v1";
interface View extends Look { space: boolean; list: boolean }
const readLook = (): View => {
  const usual = { split: false, wrap: false, space: false, list: false };
  try { return { ...usual, ...(JSON.parse(localStorage.getItem(LOOK) ?? "{}") as Partial<View>) }; } catch { return usual; }
};
const NO_NOTES: Note[] = [];
const LETTER = { added: "A", changed: "M", deleted: "D", renamed: "R" } as const;
const WORD = { added: "New", changed: "Changed", deleted: "Deleted", renamed: "Renamed" } as const;

const toValue = (s: Scope) => (s.of === "turn" ? `t:${s.turn}` : s.of === "commit" ? `c:${s.rev}` : s.of);
const toScope = (v: string): Scope => (v.startsWith("t:") ? { of: "turn", turn: Number(v.slice(2)) } : v.startsWith("c:") ? { of: "commit", rev: v.slice(2) } : { of: v as "thread" | "loose" | "branch" });

/** What somebody pressed to come here. Each press is a new one, also when it is the same place again. */
export interface Want { turn: number | null; path: string | null }

export function Changes({ thread, want, onOpen, onAsk, onPull }: { thread: CodeThread; want: Want; onOpen: (path: string) => void; onAsk: (text: string) => void; onPull: () => void }) {
  const [scope, setScope] = useState<Scope>(() => (want.turn ? { of: "turn", turn: want.turn } : { of: "thread" }));
  const [diff, setDiff] = useState<Diffed | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [flip, setFlip] = useState<Record<string, boolean>>({});
  const [look, setLook] = useState(readLook);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const [commits, setCommits] = useState<CommitLine[]>([]);
  const [nudge, setNudge] = useState(0);
  const box = useRef<HTMLDivElement>(null);
  /** The file at the top edge, to stay there when files above it change. */
  const hold = useRef<{ path: string; off: number } | null>(null);
  /** Which files opened by themselves is decided once for each, or a new one above would fold the one being read. */
  const byItself = useRef(new Map<string, boolean>());
  const id = thread.id;
  const busy = thread.state === "working" || thread.state === "asking";
  const at = toValue(scope);

  const first = useRef(want);
  useEffect(() => {
    if (first.current === want) return;
    first.current = want;
    setScope(want.turn ? { of: "turn", turn: want.turn } : { of: "thread" });
  }, [want]);

  // Read again when a turn ends or git did something, and when the person comes back from their editor.
  const settled = busy ? "busy" : `${thread.changed} ${thread.ship?.state ?? ""}`;
  useEffect(() => {
    let live = true;
    const read = () => code.diff(id, toScope(at), { space: look.space }).then((d) => {
      if (!live) return;
      setError(null);
      hold.current = topOf(box.current);
      setDiff((was) => (was && d.mark && was.mark === d.mark ? was : d));
    }, (e) => live && setError(says(e, "The changes could not be read.")));
    void read();
    // What is in the folder now also changes under the agent's hands: one git call each 5 s, for the open panel only.
    const now = at === "loose" || at === "branch";
    const timer = busy && now ? window.setInterval(() => { if (!document.hidden) void read(); }, 5000) : 0;
    const back = () => void read();
    window.addEventListener("focus", back);
    return () => { live = false; window.clearInterval(timer); window.removeEventListener("focus", back); };
  }, [id, at, settled, busy, look.space, nudge]);
  useEffect(() => { setFlip({}); setDiff(null); hold.current = null; byItself.current.clear(); }, [id, at]);
  useLayoutEffect(() => {
    const was = hold.current;
    hold.current = null;
    if (!was) return;
    const el = box.current?.querySelector<HTMLElement>(`[data-path="${CSS.escape(was.path)}"]`);
    const by = el ? el.offsetTop - box.current!.scrollTop - was.off : 0;
    if (by) box.current!.scrollTop += by;
  }, [diff]);
  useEffect(() => {
    if (busy) return;
    let live = true;
    code.commits(id).then((r) => live && setCommits(r.commits), () => live && setCommits([]));
    return () => { live = false; };
  }, [id, busy, settled]);

  const change = (what: keyof View) => setLook((was) => {
    const next = { ...was, [what]: !was[what] };
    try { localStorage.setItem(LOOK, JSON.stringify(next)); } catch { /* A private window forgets. */ }
    return next;
  });
  const notes = useNotes(id);
  // Each file gets its own notes, so that a note in one does not draw the others again.
  const noting = useMemo(() => {
    const by = new Map<string, Note[]>();
    for (const n of notes) by.set(n.path, [...(by.get(n.path) ?? []), n]);
    const add: Noting["add"] = (note) => setNotes(id, [...notesOf(id), { ...note, id: crypto.randomUUID() }]);
    const edit: Noting["change"] = (nid, text) => setNotes(id, notesOf(id).flatMap((n) => (n.id !== nid ? [n] : text === null ? [] : [{ ...n, text }])));
    const known = new Map<string, Noting>();
    return (path: string): Noting => known.get(path) ?? known.set(path, { notes: by.get(path) ?? NO_NOTES, add, change: edit }).get(path)!;
  }, [notes, id]);

  const patches = useMemo(() => byFile(diff?.patch ?? ""), [diff]);
  const files = diff?.files ?? NO_FILES;
  const marks = useMemo(() => new Map(files.map((f) => [f.path, markOf(patches.get(f.path) ?? `+${f.added}\n-${f.removed}`)])), [files, patches]);
  const seen = useSeen(id);
  const isSeen = (p: string) => seen[p] !== undefined && seen[p] === marks.get(p);
  const path = want.path;
  const isOpen = (f: Touched, i: number) => {
    if (flip[f.path] !== undefined) return flip[f.path]!;
    if (path) return f.path === path;
    let yes = byItself.current.get(f.path);
    if (yes === undefined) byItself.current.set(f.path, yes = !isSeen(f.path) && i < OPEN && f.added + f.removed < LONG);
    return yes;
  };
  const jump = useCallback((p: string) => {
    const el = box.current?.querySelector<HTMLElement>(`[data-path="${CSS.escape(p)}"]`);
    el?.scrollIntoView({ block: "start" });
    el?.querySelector<HTMLElement>(".tm-code-change-head")?.focus({ preventScroll: true });
  }, []);
  const went = useRef<Want | null>(null);
  useEffect(() => {
    if (!want.path || !diff || went.current === want) return;
    went.current = want;
    jump(want.path);
  }, [want, diff, jump]);

  const open = (p: string, yes: boolean) => setFlip((was) => ({ ...was, [p]: yes }));
  const see = (p: string, yes: boolean) => { setSeen(id, p, yes ? marks.get(p)! : null); open(p, !yes); };
  const looked = files.filter((f) => isSeen(f.path)).length;

  const choices = useMemo(() => {
    const ours = commits.filter((c) => c.ours);
    const shown = ours.length ? ours : commits.slice(0, 15);
    const out: Choice[] = [{ value: "thread", label: "This thread" }, { value: "loose", label: "Not committed yet" }];
    if (thread.base) out.push({ value: "branch", label: `All against ${thread.base}` });
    for (let t = thread.turns; t > 0; t--) if (thread.turns > 1 || at === `t:${t}`) out.push({ value: `t:${t}`, label: `Message ${t}` });
    for (const c of shown) out.push({ value: `c:${c.id}`, label: c.title, note: `${c.short} · ${formatPosted(Date.parse(c.at))}` });
    if (!out.some((o) => o.value === at)) out.push({ value: at, label: scope.of === "commit" ? `Commit ${scope.rev.slice(0, 7)}` : "These changes" });
    return out;
  }, [commits, thread.base, thread.turns, at]); // eslint-disable-line react-hooks/exhaustive-deps

  const onKeyDown = (e: React.KeyboardEvent) => {
    const from = e.target as HTMLElement;
    if (e.ctrlKey || e.metaKey || e.altKey || /^(TEXTAREA|INPUT)$/.test(from.tagName)) return;
    const heads = [...(box.current?.querySelectorAll<HTMLElement>(".tm-code-change-head") ?? [])];
    const i = heads.findIndex((h) => h.closest("section")!.contains(from));
    const here = heads[i]?.closest("section")?.getAttribute("data-path");
    if (e.key === "j" || e.key === "k") {
      const to = heads[Math.max(0, Math.min(heads.length - 1, i + (e.key === "j" ? 1 : -1)))];
      to?.focus({ preventScroll: true });
      to?.closest("section")?.scrollIntoView({ block: "start" });
    } else if (e.key === "v" && here) {
      see(here, !isSeen(here));
      heads[i + 1]?.focus();
    } else return;
    // Elsewhere a letter goes to the message box.
    e.preventDefault();
    e.stopPropagation();
  };

  const empty = scope.of === "loose" ? "Everything is committed." : scope.of === "branch" ? `Nothing here that is not in ${thread.base}.` : busy ? "What it changes appears here when it is done with this message." : "No files were changed.";
  return (
    <>
      <div className="tm-code-side-bar">
        <Select className="tm-code-pick" aria-label="Which changes" value={at} options={choices} onChange={(v) => setScope(toScope(v))} data-testid="code-scope" />
        <span className="tm-code-gap" />
        {files.length > 0 && <><span className="tm-code-looked tm-tabular" data-tip="Files you have looked at">{looked > 0 ? `${looked} of ${files.length}` : plural(files.length, "file")}</span><Count added={files.reduce((n, f) => n + f.added, 0)} removed={files.reduce((n, f) => n + f.removed, 0)} /></>}
        <button type="button" className="tm-icon-btn" aria-label="List of files" data-tip="List of files" aria-pressed={look.list} onClick={() => change("list")}><ListTree size={15} aria-hidden /></button>
        <button type="button" className="tm-icon-btn" aria-label="Side by side" data-tip="Side by side" aria-pressed={look.split} onClick={() => change("split")}><Columns2 size={15} aria-hidden /></button>
        <button type="button" className="tm-icon-btn" aria-label="How to show it" data-tip="How to show it" onClick={(e) => { const r = e.currentTarget.getBoundingClientRect(); setMenu({ x: r.right - 260, y: r.bottom + 6 }); }}><SlidersHorizontal size={15} aria-hidden /></button>
      </div>
      <div className="tm-code-review" data-list={(look.list && files.length > 1) || undefined}>
        {look.list && files.length > 1 && <FileList files={files} seen={isSeen} onPick={(p) => { open(p, true); requestAnimationFrame(() => jump(p)); }} />}
        <div className="tm-code-changes" ref={box} onKeyDown={onKeyDown} data-testid="code-changes">
          {error && <p className="tm-problem" role="alert">{error} <button type="button" className="tm-btn-text" onClick={() => setNudge((n) => n + 1)}>Try again</button></p>}
          {diff?.why && <p className="tm-code-quiet">{diff.why}{scope.of === "thread" && thread.turns > 0 && <> <button type="button" className="tm-btn-text" onClick={() => setScope({ of: "loose" })}>Show what is not committed</button></>}</p>}
          {diff && !diff.why && !files.length && <p className="tm-code-quiet">{empty}</p>}
          {files.map((f, i) => {
            const shows = isOpen(f, i);
            return (
              <section key={f.path} className="tm-code-change" data-path={f.path} data-seen={isSeen(f.path) || undefined}>
                <div className="tm-code-change-top">
                  <button type="button" className="tm-code-change-head" aria-expanded={shows} onClick={() => open(f.path, !shows)}>
                    <ChevronRight size={13} className="tm-code-turnable" aria-hidden />
                    <span className="tm-mono" data-file={f.path} title={f.was ? `${f.was} → ${f.path}` : f.path}><b>{fileName(f.path)}</b> <small>{f.was ? `was ${f.was}` : f.path.split("/").slice(0, -1).join("/")}</small></span>
                    {f.status && f.status !== "changed" && <span className="tm-code-status" data-is={f.status}>{WORD[f.status]}</span>}
                    <Count added={f.added} removed={f.removed} />
                  </button>
                  <span className="tm-code-change-do">
                    <Copy text={f.path} what="the path" />
                    {f.status !== "deleted" && <button type="button" className="tm-icon-btn tm-code-copy" aria-label={`Open ${fileName(f.path)}`} data-tip="Open the file" onClick={() => onOpen(f.path)}><ExternalLink size={13} aria-hidden /></button>}
                  </span>
                  <button type="button" className="tm-icon-btn tm-code-see" aria-label={`Looked at ${fileName(f.path)}`} aria-pressed={isSeen(f.path)} data-tip={isSeen(f.path) ? "Not looked at yet" : "I have looked at it"} data-keys="V" onClick={() => see(f.path, !isSeen(f.path))}>{isSeen(f.path) ? <CircleCheck size={15} aria-hidden /> : <Circle size={15} aria-hidden />}</button>
                </div>
                {shows && <FileDiff key={at} id={id} at={at} file={f} patch={patches.get(f.path)} mark={diff?.mark} space={look.space} split={look.split} wrap={look.wrap} noting={noting(f.path)} />}
              </section>
            );
          })}
        </div>
      </div>
      <Ship thread={thread} busy={busy} onAsk={onAsk} onPull={onPull} />
      {menu && <Menu at={menu} title="How to show it" onClose={() => setMenu(null)} items={[
        { label: "Wrap long lines", on: look.wrap || look.split, run: () => change("wrap") },
        { label: "Leave out spaces and indents", on: look.space, run: () => change("space") },
        { label: "Open all files", run: () => setFlip(Object.fromEntries(files.map((f) => [f.path, true]))) },
        { label: "Fold all files", run: () => setFlip(Object.fromEntries(files.map((f) => [f.path, false]))) },
        ...(looked > 0 ? [{ label: "Look at all of them again", run: () => { for (const f of files) setSeen(id, f.path, null); setFlip({}); } }] : []),
      ]} />}
    </>
  );
}
const NO_FILES: Touched[] = [];
/** One look at the files, each time the changes are read. */
function topOf(box: HTMLElement | null) {
  if (!box || box.scrollTop < 4) return null;
  const el = [...box.querySelectorAll<HTMLElement>(":scope > [data-path]")].find((s) => s.offsetTop + s.offsetHeight > box.scrollTop);
  return el ? { path: el.dataset.path!, off: el.offsetTop - box.scrollTop } : null;
}
const plural = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;

/** One file. What did not fit in the whole patch, and more lines around a change, are asked for by themselves. */
const FileDiff = memo(function FileDiff({ id, at, file, patch, mark, space, split, wrap, noting }: { id: string; at: string; file: Touched; patch: string | undefined; mark?: string; space: boolean; split: boolean; wrap: boolean; noting: Noting }) {
  const [around, setAround] = useState(0);
  const [own, setOwn] = useState<string | null>(null);
  const asks = !patch || around > 0;
  useEffect(() => {
    if (!asks) return setOwn(null);
    let live = true;
    code.diff(id, toScope(at), { path: file.path, space, around }).then((d) => live && setOwn(d.patch), () => live && setOwn((was) => was ?? ""));
    return () => { live = false; };
  }, [id, at, file.path, space, around, asks, mark]);
  const look = useMemo(() => ({ split, wrap }), [split, wrap]);
  const more = useCallback(() => setAround((n) => (n === 0 ? 25 : WHOLE)), []);
  if (file.binary) return <p className="tm-code-nodiff">This is not text, so there are no lines to show.</p>;
  const shown = (asks ? own : null) ?? patch;
  if (shown === undefined) return <p className="tm-code-quiet">Reading…</p>;
  if (space && !file.added && !file.removed) return <p className="tm-code-nodiff">Only spaces and indents changed.</p>;
  return <DiffLines path={file.path} patch={shown} noting={noting} look={look} onMore={around < WHOLE ? more : undefined} />;
});

/** The changed files by folder. */
const FileList = memo(function FileList({ files, seen, onPick }: { files: Touched[]; seen: (path: string) => boolean; onPick: (path: string) => void }) {
  const folders = useMemo(() => {
    const by = new Map<string, Touched[]>();
    for (const f of files) {
      const dir = f.path.split("/").slice(0, -1).join("/");
      by.set(dir, [...(by.get(dir) ?? []), f]);
    }
    return [...by].sort(([a], [b]) => a.localeCompare(b));
  }, [files]);
  return (
    <nav className="tm-code-filelist" aria-label="Changed files" data-testid="code-filelist">
      {folders.map(([dir, inside]) => (
        <div key={dir}>
          {dir && <p className="tm-mono" title={dir}>{dir}</p>}
          {inside.map((f) => (
            <button key={f.path} type="button" title={f.path} data-seen={seen(f.path) || undefined} onClick={() => onPick(f.path)}>
              <span className="tm-mono">{fileName(f.path)}</span>
              {f.status && <abbr title={WORD[f.status]} data-is={f.status}>{LETTER[f.status]}</abbr>}
            </button>
          ))}
        </div>
      ))}
    </nav>
  );
}, (a, b) => a.files === b.files && a.files.every((f) => a.seen(f.path) === b.seen(f.path)));

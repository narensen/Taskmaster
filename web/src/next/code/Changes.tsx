import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ArrowDownToLine, Check, ChevronRight, Columns2, ExternalLink, GitCommitHorizontal, GitMerge, GitPullRequestArrow, WrapText } from "lucide-react";
import { Select } from "../ui/Select";
import { code, type CodeThread, type Diffed, type GitState } from "./codeApi";
import { says } from "./codeStore";
import { openLinkedFile } from "../../fileLinks";
import { Copy } from "./Copy";
import { DiffLines, type Look, type Noting } from "./DiffLines";
import { setNotes, notesOf, useNotes, type Note } from "./notes";
import { byFile } from "./threadLog";
import { Count, fileName } from "./TurnView";

/** Files that open by themselves. More than this and the person picks. */
const OPEN = 6;
const LONG = 400;
const LOOK = "taskmaster.code.look.v1";
const readLook = (): Look => {
  try { return { split: false, wrap: false, ...(JSON.parse(localStorage.getItem(LOOK) ?? "{}") as Partial<Look>) }; } catch { return { split: false, wrap: false }; }
};
const NO_NOTES: Note[] = [];

export function Changes({ thread, turn, path, onTurn, onAsk }: {
  thread: CodeThread;
  /** One message's change, or `null` for all of them. */
  turn: number | null;
  path: string | null;
  onTurn: (turn: number | null) => void;
  onAsk: (text: string) => void;
}) {
  const [diff, setDiff] = useState<Diffed | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [flip, setFlip] = useState<Record<string, boolean>>({});
  const box = useRef<HTMLDivElement>(null);
  const busy = thread.state === "working" || thread.state === "asking";

  // Read again when a turn ends, and when files are brought back. Never while words arrive.
  useEffect(() => {
    let live = true;
    code.diff(thread.id, turn).then((d) => { if (live) { setDiff(d); setError(null); } }, (e) => live && setError(says(e, "The changes could not be read.")));
    return () => { live = false; };
  }, [thread.id, turn, busy, thread.changed]);
  useEffect(() => setFlip({}), [thread.id, turn]);

  const [look, setLook] = useState(readLook);
  const turnLook = (what: keyof Look) => setLook((was) => {
    const next = { ...was, [what]: !was[what] };
    try { localStorage.setItem(LOOK, JSON.stringify(next)); } catch { /* A private window forgets. */ }
    return next;
  });
  const notes = useNotes(thread.id);
  // Each file gets its own notes, so that a note in one does not draw the others again.
  const noting = useMemo(() => {
    const by = new Map<string, Note[]>();
    for (const n of notes) by.set(n.path, [...(by.get(n.path) ?? []), n]);
    const add: Noting["add"] = (note) => setNotes(thread.id, [...notesOf(thread.id), { ...note, id: crypto.randomUUID() }]);
    const change: Noting["change"] = (id, text) => setNotes(thread.id, notesOf(thread.id).flatMap((n) => (n.id !== id ? [n] : text === null ? [] : [{ ...n, text }])));
    return (path: string): Noting => ({ notes: by.get(path) ?? NO_NOTES, add, change });
  }, [notes, thread.id]);

  const patches = useMemo(() => byFile(diff?.patch ?? ""), [diff]);
  const files = diff?.files ?? [];
  const isOpen = (p: string, i: number, lines: number) => flip[p] ?? (p === path || (!path && i < OPEN && lines < LONG));
  useEffect(() => {
    if (path && diff) box.current?.querySelector(`[data-path="${CSS.escape(path)}"]`)?.scrollIntoView({ block: "start" });
  }, [path, diff]);

  const turns = [{ value: "", label: "Everything in this thread" }, ...Array.from({ length: thread.turns }, (_, i) => ({ value: String(thread.turns - i), label: `Message ${thread.turns - i}` }))];
  return (
    <>
      <div className="tm-code-side-bar"><Select className="tm-code-pick" aria-label="Which changes" value={turn ? String(turn) : ""} options={turns} onChange={(v) => onTurn(v ? Number(v) : null)} /><span className="tm-code-gap" />{files.length > 0 && <Count added={files.reduce((n, f) => n + f.added, 0)} removed={files.reduce((n, f) => n + f.removed, 0)} />}
        <button type="button" className="tm-icon-btn" aria-label="Side by side" data-tip="Side by side" aria-pressed={look.split} onClick={() => turnLook("split")}><Columns2 size={15} aria-hidden /></button>
        <button type="button" className="tm-icon-btn" aria-label="Wrap long lines" data-tip="Wrap long lines" aria-pressed={look.wrap || look.split} disabled={look.split} onClick={() => turnLook("wrap")}><WrapText size={15} aria-hidden /></button>
      </div>
      <div className="tm-code-changes" ref={box} data-testid="code-changes">
        {error && <p className="tm-problem" role="alert">{error}</p>}
        {diff?.why && <p className="tm-code-quiet">{diff.why}</p>}
        {diff && !diff.why && !files.length && <p className="tm-code-quiet">{busy ? "What it changes appears here when it is done with this message." : "No files were changed."}</p>}
        {files.map((f, i) => {
          const open = isOpen(f.path, i, f.added + f.removed);
          const patch = patches.get(f.path);
          return (
            <section key={f.path} className="tm-code-change" data-path={f.path}>
              <div className="tm-code-change-top">
              <button type="button" className="tm-code-change-head" aria-expanded={open} onClick={() => setFlip((was) => ({ ...was, [f.path]: !open }))}>
                <ChevronRight size={13} className="tm-code-turnable" aria-hidden />
                <span className="tm-mono" title={f.path}><b>{fileName(f.path)}</b> <small>{f.path.split("/").slice(0, -1).join("/")}</small></span>
                <Count added={f.added} removed={f.removed} />
              </button>
              <span className="tm-code-change-do"><Copy text={f.path} what="the path" /><button type="button" className="tm-icon-btn tm-code-copy" aria-label={`Open ${fileName(f.path)}`} data-tip="Open the file" onClick={() => openLinkedFile(`${thread.cwd}/${f.path}`)}><ExternalLink size={13} aria-hidden /></button></span>
              </div>
              {open && (patch ? <DiffLines path={f.path} patch={patch} noting={noting(f.path)} look={look} /> : <Rest id={thread.id} turn={turn} path={f.path} noting={noting(f.path)} look={look} />)}
            </section>
          );
        })}
      </div>
      <Git thread={thread} busy={busy} onAsk={onAsk} />
    </>
  );
}

/** A file that did not fit in the whole patch is asked for by itself. */
function Rest({ id, turn, path, noting, look }: { id: string; turn: number | null; path: string; noting: Noting; look: Look }) {
  const [patch, setPatch] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    code.diff(id, turn, path).then((d) => live && setPatch(d.patch), () => live && setPatch(""));
    return () => { live = false; };
  }, [id, turn, path]);
  return patch === null ? <p className="tm-code-quiet">Reading…</p> : <DiffLines path={path} patch={patch} noting={noting} look={look} />;
}

const plural = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;

function Git({ thread, busy, onAsk }: { thread: CodeThread; busy: boolean; onAsk: (text: string) => void }) {
  const [git, setGit] = useState<GitState | null>(null);
  const [doing, setDoing] = useState<string | null>(null);
  const [message, setMessage] = useState("");
  const [note, setNote] = useState<{ text: string; bad?: boolean } | null>(null);
  const load = useCallback(() => code.git(thread.id).then(setGit, () => setGit(null)), [thread.id]);
  useEffect(() => void load(), [load, busy, thread.changed]);
  useEffect(() => { setNote(null); setMessage(""); }, [thread.id]);
  if (!git?.git) return null;
  const run = async (what: string, act: () => Promise<string>) => {
    setDoing(what);
    setNote(null);
    try {
      setNote({ text: await act() });
    } catch (e) {
      setNote({ text: says(e, "That did not work."), bad: true });
    }
    setDoing(null);
    void load();
  };
  const loose = git.changed?.length ?? 0;
  const own = Boolean(thread.branch && git.base);
  const off = busy || doing !== null;
  return (
    <footer className="tm-code-git" data-testid="code-git">
      <p className="tm-code-git-line">
        <span className="tm-mono">{git.branch ?? "no branch"}</span>
        <small>{[own && git.ahead ? `${plural(git.ahead, "commit")} ahead of ${git.base}` : null, own && git.behind ? `${git.behind} behind` : null, loose ? `${plural(loose, "file")} not committed` : "Everything is committed"].filter(Boolean).join(" · ")}</small>
      </p>
      {loose > 0 && (
        <form className="tm-code-commit" onSubmit={(e) => { e.preventDefault(); void run("commit", async () => { await code.commit(thread.id, message); setMessage(""); return "Committed what this thread changed."; }); }}>
          <input className="tm-input" value={message} onChange={(e) => setMessage(e.target.value)} placeholder={thread.title} aria-label="Commit message" />
          <button type="submit" className="tm-btn-accent" disabled={off}><GitCommitHorizontal size={14} aria-hidden /> {doing === "commit" ? "Committing…" : "Commit"}</button>
        </form>
      )}
      <div className="tm-code-git-do">
        {own && (git.behind ?? 0) > 0 && <button type="button" className="tm-btn-subtle" disabled={off || loose > 0} onClick={() => void run("update", async () => {
          if (await code.update(thread.id)) return `It has what is new in ${git.base} now.`;
          onAsk(`Bringing in ${git.base} left conflicts. Resolve them so that both sides keep what they meant, and run the tests.`);
          return "Both sides changed the same lines. The agent is asked to sort it out.";
        })}><ArrowDownToLine size={14} aria-hidden /> Bring in {git.base}</button>}
        {own && (git.ahead ?? 0) > 0 && <button type="button" className="tm-btn-subtle" disabled={off || loose > 0} onClick={() => void run("merge", async () => { await code.merge(thread.id); return `It is in ${git.base} now.`; })}><GitMerge size={14} aria-hidden /> Merge into {git.base}</button>}
        {thread.pr ? <a className="tm-btn-subtle" href={thread.pr} target="_blank" rel="noreferrer"><ExternalLink size={14} aria-hidden /> Open the pull request</a>
          : own && git.remote && (git.ahead ?? 0) > 0 && <button type="button" className="tm-btn-subtle" disabled={off || loose > 0} onClick={() => void run("pr", async () => { await code.pullRequest(thread.id, thread.title, ""); return "The pull request is open."; })}><GitPullRequestArrow size={14} aria-hidden /> {doing === "pr" ? "Pushing…" : "Pull request"}</button>}
      </div>
      {note && <p className="tm-code-note" data-bad={note.bad || undefined} role="status">{!note.bad && <Check size={13} aria-hidden />} {note.text}</p>}
    </footer>
  );
}

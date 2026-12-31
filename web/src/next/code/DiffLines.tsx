import { Fragment, memo, useEffect, useMemo, useRef, useState, type PointerEvent } from "react";
import { UnfoldVertical, X } from "lucide-react";
import { buildSplitRows, computeIntralineMap, DiffCodeText, parseSinglePatch, useDiffTokens } from "../../components/CodeDiff";
import type { Note } from "./notes";

/** A generated file may have a hundred thousand lines. Nobody reads them all. */
const SHOW = 700;
type Line = ReturnType<typeof parseSinglePatch>[number];

export interface Noting { notes: Note[]; add: (note: Omit<Note, "id">) => void; change: (id: string, text: string | null) => void }
export interface Look { split: boolean; wrap: boolean }
const PLAIN: Look = { split: false, wrap: false };

/** The changed lines of one file. With `noting`, a press or a drag on the line numbers says something about them. */
export const DiffLines = memo(function DiffLines({ path, patch, noting, look = PLAIN, onMore }: { path: string; patch: string; noting?: Noting; look?: Look; /** Shows more of the lines that did not change. */ onMore?: () => void }) {
  const [all, setAll] = useState(false);
  const every = useMemo(() => {
    const lines = parseSinglePatch(patch);
    // Some engines send the lines without the line that says where they are.
    return lines.length ? lines : parseSinglePatch(`@@ -1 +1 @@\n${patch}`);
  }, [patch]);
  const lines = useMemo(() => (all || every.length <= SHOW ? every : every.slice(0, SHOW)), [every, all]);
  const tokens = useDiffTokens(path, lines);
  const intra = useMemo(() => computeIntralineMap(lines), [lines]);
  const rows = useMemo(() => (look.split ? buildSplitRows(lines) : null), [lines, look.split]);
  /** The lines being marked, by their place in `lines`, on one side only. */
  const [mark, setMark] = useState<{ from: number; to: number; old: boolean; writing: boolean } | null>(null);
  const drag = useRef(false);
  useEffect(() => { setMark(null); }, [patch]);
  useEffect(() => {
    const up = () => { if (drag.current) { drag.current = false; setMark((m) => m && { ...m, writing: true }); } };
    window.addEventListener("pointerup", up);
    return () => window.removeEventListener("pointerup", up);
  }, []);
  if (!lines.length) return <p className="tm-code-nodiff">There are no lines to show, as in a picture or an empty file.</p>;

  const on = (l: Line, old: boolean) => (old ? l.kind === "del" : l.kind === "add" || l.kind === "ctx");
  const nr = (l: Line, old: boolean) => (old ? l.old : l.new) ?? 0;
  const marked = (i: number, l: Line) => Boolean(mark && i >= Math.min(mark.from, mark.to) && i <= Math.max(mark.from, mark.to) && on(l, mark.old));
  const chosen = mark ? lines.slice(Math.min(mark.from, mark.to), Math.max(mark.from, mark.to) + 1).filter((l) => on(l, mark.old)) : [];
  const last = mark ? Math.max(mark.from, mark.to) : -1;
  const save = (text: string) => {
    if (mark && text.trim() && chosen.length) noting!.add({ path, from: nr(chosen[0]!, mark.old), to: nr(chosen.at(-1)!, mark.old), old: mark.old, code: chosen.map((l) => l.text).join("\n"), text: text.trim() });
    setMark(null);
  };

  const number = (l: Line, i: number, at: number | undefined) => {
    if (!noting || !at) return <span className="tm-dl-no" role="cell">{at}</span>;
    const old = l.kind === "del";
    return (
      <button type="button" tabIndex={-1} className="tm-dl-no" aria-label={`Write about line ${at}`}
        onPointerDown={(e: PointerEvent) => { if (e.button) return; e.preventDefault(); drag.current = true; setMark(e.shiftKey && mark ? { ...mark, to: i, writing: false } : { from: i, to: i, old, writing: false }); }}
        onPointerEnter={() => { if (drag.current) setMark((m) => m && { ...m, to: i }); }}
        onClick={(e) => { if (!e.detail) setMark({ from: i, to: i, old, writing: true }); }}>{at}</button>
    );
  };
  const words = (l: Line, i: number) => (
    <span className="tm-dl-code" role="cell"><span className="sr-only">{l.kind === "add" ? "Added: " : l.kind === "del" ? "Removed: " : ""}</span><DiffCodeText text={l.text} tokens={tokens?.get(i)} intra={intra.get(i)} kind={l.kind === "hunk" ? "ctx" : l.kind} /></span>
  );
  /** What stands under a line: notes about it, and the one being written. */
  const under = (...here: [Line | undefined, number | undefined][]) => {
    if (!noting) return null;
    const mine = noting.notes.filter((n) => here.some(([l]) => l && on(l, n.old) && nr(l, n.old) === n.to));
    const now = mark?.writing && here.some(([l, i]) => l && i === last);
    if (!mine.length && !now) return null;
    return <div className="tm-dl-notes" role="row"><div role="cell">{mine.map((n) => <Written key={n.id} note={n} onChange={(text) => noting.change(n.id, text)} />)}{now && <Writing lines={chosen.length} onDone={save} />}</div></div>;
  };
  const gap = (text: string, i: number) => {
    // At the top of a file there is nothing left out.
    if (i === 0 && (lines[1]?.new ?? lines[1]?.old) === 1) return null;
    const where = /@@ .*? @@ ?(.*)$/.exec(text)?.[1] || "…";
    return <div role="row" className="tm-dl is-hunk"><span role="cell">{onMore ? <button type="button" aria-label="Show more lines" data-tip="More lines around the changes" onClick={onMore}><UnfoldVertical size={12} aria-hidden /> {where}</button> : where}</span></div>;
  };
  return (
    <div className="tm-code-diff tm-mono" role="table" aria-label={`Changes in ${path}`} data-split={look.split || undefined} data-wrap={look.wrap || look.split || undefined}>
      <div role="rowgroup">
        {rows ? rows.map((r, k) => {
          if (r.kind === "hunk") return <Fragment key={k}>{gap(r.hunkText ?? "", k)}</Fragment>;
          const half = (l: Line | undefined, i: number | undefined, left: boolean) => (l && i !== undefined
            ? <div className={`tm-dl is-${l.kind}`} data-marked={(marked(i, l) && (l.kind !== "ctx" || !left)) || undefined}>{number(l, i, left ? l.old : l.new)}{words(l, i)}</div>
            : <div className="tm-dl is-none" />);
          return <Fragment key={k}><div role="row" className="tm-dl-pair">{half(r.left, r.leftIdx, true)}{half(r.right, r.rightIdx, false)}</div>{under([r.left?.kind === "ctx" ? undefined : r.left, r.leftIdx], [r.right, r.rightIdx])}</Fragment>;
        }) : lines.map((l, i) => {
          if (l.kind === "hunk") return <Fragment key={i}>{gap(l.text, i)}</Fragment>;
          return <Fragment key={i}><div role="row" className={`tm-dl is-${l.kind}`} data-marked={marked(i, l) || undefined}>{number(l, i, l.new ?? l.old)}{words(l, i)}</div>{under([l, i])}</Fragment>;
        })}
      </div>
      {lines.length < every.length && <button type="button" className="tm-btn-text" onClick={() => setAll(true)}>Show {every.length - lines.length} more lines</button>}
    </div>
  );
});

export function Writing({ lines, was = "", onDone }: { lines: number; was?: string; onDone: (text: string) => void }) {
  const [text, setText] = useState(was);
  return (
    <form className="tm-code-noting" onSubmit={(e) => { e.preventDefault(); onDone(text); }}>
      <textarea autoFocus rows={Math.min(8, Math.max(2, text.split("\n").length))} value={text} onChange={(e) => setText(e.target.value)} placeholder={lines > 1 ? `About these ${lines} lines` : "About this line"} aria-label="Your note" data-testid="code-note-text"
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing) return;
          if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); onDone(text); }
          if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onDone(was); }
        }} />
      <div><button type="button" className="tm-btn-subtle" onClick={() => onDone(was)}>Cancel</button><button type="submit" className="tm-btn-accent" disabled={!text.trim()}>{was ? "Save" : "Add note"}</button></div>
    </form>
  );
}

function Written({ note, onChange }: { note: Note; onChange: (text: string | null) => void }) {
  const [editing, setEditing] = useState(false);
  if (editing) return <Writing lines={1} was={note.text} onDone={(text) => { setEditing(false); if (text.trim() && text !== note.text) onChange(text.trim()); }} />;
  return (
    <div className="tm-code-noted" data-testid="code-note">
      <button type="button" data-tip="Change it" onClick={() => setEditing(true)}>{note.text}</button>
      <button type="button" className="tm-icon-btn" aria-label="Take this note back" onClick={() => onChange(null)}><X size={13} aria-hidden /></button>
    </div>
  );
}

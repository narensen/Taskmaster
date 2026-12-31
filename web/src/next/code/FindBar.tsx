import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { ChevronDown, ChevronUp, X } from "lucide-react";

const MOST = 2000;
const TURNS = "[data-testid=code-turn]";
const ALL = "tm-find";
const NOW = "tm-find-now";
interface Marks { set: (name: string, mark: unknown) => void; delete: (name: string) => void }
const marks = () => (globalThis.CSS as unknown as { highlights?: Marks } | undefined)?.highlights;
const Mark = () => (globalThis as unknown as { Highlight: new (...all: Range[]) => unknown }).Highlight;

/** Every place the words stand, also where colours or bold letters cut them into pieces. */
export function placesOf(root: HTMLElement, words: string, blocks = TURNS): Range[] {
  const q = words.toLowerCase();
  const out: Range[] = [];
  if (!q) return out;
  for (const block of root.querySelectorAll<HTMLElement>(blocks)) {
    const walk = document.createTreeWalker(block, NodeFilter.SHOW_TEXT);
    const nodes: { node: Text; from: number }[] = [];
    let text = "";
    while (walk.nextNode()) {
      const node = walk.currentNode as Text;
      nodes.push({ node, from: text.length });
      text += node.data;
    }
    const low = text.toLowerCase();
    let i = 0;
    const place = (at: number) => {
      while (i > 0 && nodes[i]!.from > at) i--;
      while (i + 1 < nodes.length && nodes[i + 1]!.from <= at) i++;
      return [nodes[i]!.node, Math.min(at - nodes[i]!.from, nodes[i]!.node.length)] as const;
    };
    for (let at = low.indexOf(q); at >= 0 && out.length < MOST; at = low.indexOf(q, at + q.length)) {
      const range = document.createRange();
      range.setStart(...place(at));
      // The end belongs to the piece its last letter is in.
      const [node, off] = place(at + q.length - 1);
      range.setEnd(node, Math.min(off + 1, node.length));
      out.push(range);
    }
  }
  return out;
}

/** Looks through the open conversation, or through a file. Work: one walk over what is shown, per pause in typing. */
export function FindBar({ column, scroller, turns, blocks = TURNS, down, more, onLeave, onClose }: {
  column: React.RefObject<HTMLElement | null>;
  scroller: React.RefObject<HTMLElement | null>;
  /** Whatever is looked through. It is looked through again when this changes. */
  turns: unknown;
  blocks?: string;
  /** The next place is further down, as in a file. In a conversation it is the one before. */
  down?: boolean;
  /** There are earlier messages that are not loaded. */
  more?: () => void;
  /** The reader is taken somewhere, so the page stops following the end. */
  onLeave: () => void;
  onClose: () => void;
}) {
  const [words, setWords] = useState("");
  const [found, setFound] = useState<Range[]>([]);
  const [at, setAt] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const asked = useRef("");
  useLayoutEffect(() => { input.current?.focus(); }, []);

  useEffect(() => {
    const timer = window.setTimeout(() => {
      const all = column.current ? placesOf(column.current, words.trim(), blocks) : [];
      setFound(all);
      // New words begin at the newest place. More of the conversation leaves one where one was.
      if (asked.current !== words) setAt(down ? 0 : Math.max(0, all.length - 1));
      else setAt((was) => Math.min(was, Math.max(0, all.length - 1)));
      asked.current = words;
    }, 90);
    return () => window.clearTimeout(timer);
  }, [words, turns, column, blocks, down]);

  useEffect(() => {
    const has = marks();
    if (!has) return;
    if (found.length) has.set(ALL, new (Mark())(...found));
    else has.delete(ALL);
    return () => has.delete(ALL);
  }, [found]);

  const show = useCallback((range: Range | undefined) => {
    const has = marks();
    has?.delete(NOW);
    const box = scroller.current;
    if (!range || !box) return;
    has?.set(NOW, new (Mark())(range));
    onLeave();
    const near = () => {
      const r = range.getBoundingClientRect();
      const b = box.getBoundingClientRect();
      if (r.height && r.top >= b.top + 60 && r.bottom <= b.bottom - 40) return;
      if (!r.height) range.startContainer.parentElement?.scrollIntoView({ block: "center" });
      else box.scrollTop += r.top - b.top - b.height / 3;
    };
    near();
    // A turn that was out of sight gets its true height only now.
    requestAnimationFrame(near);
  }, [scroller, onLeave]);
  const now = found[at];
  useEffect(() => { if (words.trim()) show(now); }, [now, show]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => () => marks()?.delete(NOW), []);

  const go = (by: number) => found.length && setAt((at + by + found.length) % found.length);
  return (
    <div className="tm-code-seekbar" role="search" data-testid="code-find-bar">
      <input ref={input} value={words} onChange={(e) => setWords(e.target.value)} placeholder={down ? "Find in this file" : "Find in this thread"} aria-label={down ? "Find in this file" : "Find in this thread"}
        onKeyDown={(e) => {
          if (e.key === "Enter") { e.preventDefault(); go(e.shiftKey !== Boolean(down) ? 1 : -1); }
          if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onClose(); }
        }} />
      <span className="tm-tabular" role="status">{words.trim() ? (found.length ? `${at + 1} of ${found.length}${found.length === MOST ? "+" : ""}` : "Nothing") : ""}</span>
      {more && words.trim() && <button type="button" className="tm-btn-text" onClick={more}>Earlier too</button>}
      <button type="button" className="tm-icon-btn" aria-label="Further up" data-tip="Further up" data-keys={down ? "Shift Enter" : "Enter"} disabled={!found.length} onClick={() => go(-1)}><ChevronUp size={15} aria-hidden /></button>
      <button type="button" className="tm-icon-btn" aria-label="Further down" data-tip="Further down" data-keys={down ? "Enter" : "Shift Enter"} disabled={!found.length} onClick={() => go(1)}><ChevronDown size={15} aria-hidden /></button>
      <button type="button" className="tm-icon-btn" aria-label="Close" onClick={onClose}><X size={15} aria-hidden /></button>
    </div>
  );
}

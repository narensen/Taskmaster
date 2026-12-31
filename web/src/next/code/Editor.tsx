import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import type { ThemedToken } from "../../files/highlight";

/** Lines drawn together. Those out of sight cost no layout. */
const CHUNK = 100;
const HEIGHT = 20;
const TAB = 4;

const width = (line: string) => { let n = 0; for (const c of line) n += c === "\t" ? TAB - (n % TAB) : 1; return n; };

const Chunk = memo(function Chunk({ first, lines, tokens, mark }: { first: number; lines: string[]; tokens: (ThemedToken[] | undefined)[]; mark: number | null }) {
  return (
    <div className="tm-src-chunk" style={{ containIntrinsicSize: `auto ${lines.length * HEIGHT}px` }}>
      {lines.map((text, i) => (
        <div key={i} className="tm-src-line" data-n={first + i} data-mark={mark === first + i || undefined}>
          {tokens[i] ? tokens[i]!.map((t, j) => <span key={j} style={t.color ? { color: t.color } : undefined}>{t.content}</span>) : text}{"\n"}
        </div>
      ))}
    </div>
  );
}, (a, b) => a.first === b.first && a.mark === b.mark && a.lines.length === b.lines.length && a.lines.every((l, i) => l === b.lines[i] && a.tokens[i] === b.tokens[i]));

/** A file to read and to change in the same place. The words one types lie over the coloured ones. */
export function Editor({ path, text, fixed, line, onChange, onSave, onMarked, scroller }: {
  path: string;
  text: string;
  /** Only to read. */
  fixed?: boolean;
  /** A line to show, from 1. `at` makes the same line asked for again count anew. */
  line: { n: number; at: number } | null;
  onChange: (text: string) => void;
  onSave: () => void;
  /** The lines the selection touches, or null when nothing is selected. */
  onMarked: (lines: { from: number; to: number } | null) => void;
  scroller: React.RefObject<HTMLDivElement | null>;
}) {
  const lines = useMemo(() => text.split("\n"), [text]);
  const [coloured, setColoured] = useState<{ lines: string[]; tokens: ThemedToken[][] } | null>(null);
  const area = useRef<HTMLTextAreaElement>(null);
  const wide = useMemo(() => lines.reduce((most, l) => Math.max(most, l.length > most / TAB ? width(l) : 0), 0), [lines]);

  // The whole file is read by the colours again only when typing pauses.
  useEffect(() => {
    let live = true;
    const timer = window.setTimeout(() => {
      void import("../../files/highlight").then((m) => m.tokenize(text, path)).then((tokens) => live && setColoured(tokens && { lines, tokens }), () => undefined);
    }, coloured ? 260 : 0);
    return () => { live = false; window.clearTimeout(timer); };
  }, [text, path]); // eslint-disable-line react-hooks/exhaustive-deps

  // Until then every line that is the same keeps its colours, counted from the top and from the end.
  const tokens = useMemo(() => {
    if (!coloured) return [];
    const moved = coloured.lines.length - lines.length;
    return lines.map((l, i) => (coloured.lines[i] === l ? coloured.tokens[i] : coloured.lines[i + moved] === l ? coloured.tokens[i + moved] : undefined));
  }, [coloured, lines]);

  useLayoutEffect(() => {
    if (line && scroller.current) scroller.current.scrollTop = Math.max(0, (line.n - 1) * HEIGHT - scroller.current.clientHeight / 3);
  }, [line, path, scroller]);

  const put = (what: string) => document.execCommand("insertText", false, what);
  const keys = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.nativeEvent.isComposing) return;
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") { e.preventDefault(); return onSave(); }
    // Escape lets go, so that Tab moves on for those who go by keys alone.
    if (e.key === "Escape") { e.stopPropagation(); return e.currentTarget.blur(); }
    if (fixed || e.ctrlKey || e.metaKey || e.altKey) return;
    const el = e.currentTarget;
    const from = text.lastIndexOf("\n", el.selectionStart - 1) + 1;
    if (e.key === "Enter") {
      const indent = /^[\t ]*/.exec(text.slice(from, el.selectionStart))![0];
      if (indent) { e.preventDefault(); put(`\n${indent}`); }
    } else if (e.key === "Tab") {
      e.preventDefault();
      const step = /^\t/m.test(text) ? "\t" : /^ {2}\S/m.test(text) ? "  " : "    ";
      const end = el.selectionEnd;
      if (!e.shiftKey && !text.slice(el.selectionStart, end).includes("\n")) return void put(step);
      const block = text.slice(from, end);
      const next = block.replace(/^/gm, e.shiftKey ? "" : step).replace(e.shiftKey ? /^(\t| {1,4})/gm : /^$/gm, "");
      if (next === block) return;
      el.setSelectionRange(from, end);
      put(next);
      el.setSelectionRange(from, from + next.length);
    }
  };
  const marked = () => {
    const el = area.current;
    if (!el || el.selectionStart === el.selectionEnd) return onMarked(null);
    const nr = (at: number) => text.slice(0, at).split("\n").length;
    onMarked({ from: nr(el.selectionStart), to: nr(Math.max(el.selectionStart, el.selectionEnd - 1)) });
  };

  const look = useRef(marked);
  look.current = marked;
  // React's own `onSelect` misses a selection that was not made with the mouse or the keys.
  useEffect(() => {
    const changed = () => { if (document.activeElement === area.current) look.current(); };
    document.addEventListener("selectionchange", changed);
    return () => document.removeEventListener("selectionchange", changed);
  }, []);

  const chunks = [];
  for (let i = 0; i < lines.length; i += CHUNK) chunks.push(<Chunk key={i} first={i + 1} lines={lines.slice(i, i + CHUNK)} tokens={tokens.slice(i, i + CHUNK)} mark={line && line.n > i && line.n <= i + CHUNK ? line.n : null} />);
  return (
    <div className="tm-src tm-mono" ref={scroller}>
      <div className="tm-src-in" style={{ "--digits": String(lines.length).length, minWidth: `max(100%, calc(${wide + 4}ch + var(--gutter)))` } as React.CSSProperties}>
        <div aria-hidden>{chunks}</div>
        <textarea ref={area} value={text} readOnly={fixed} spellCheck={false} autoCapitalize="off" autoComplete="off" wrap="off" aria-label={path} data-testid="code-editor"
          onChange={(e) => onChange(e.target.value)} onKeyDown={keys} onBlur={marked} />
      </div>
    </div>
  );
}

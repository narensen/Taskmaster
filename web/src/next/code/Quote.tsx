import { useEffect, useState, type RefObject } from "react";
import { TextQuote } from "lucide-react";

/** Words marked in the conversation can go into the message, as what it is about. */
export function Quote({ column, onQuote }: { column: RefObject<HTMLElement | null>; onQuote: (words: string) => void }) {
  const [at, setAt] = useState<{ x: number; y: number; words: string } | null>(null);
  useEffect(() => {
    // Looked at when marking is over, not for every letter of it.
    const look = () => {
      const marked = window.getSelection();
      const words = marked?.toString().trim() ?? "";
      if (!marked?.rangeCount || words.length < 2 || !column.current?.contains(marked.getRangeAt(0).commonAncestorContainer)) return setAt(null);
      const r = marked.getRangeAt(0).getBoundingClientRect();
      setAt({ x: Math.max(60, Math.min(r.left + r.width / 2, window.innerWidth - 60)), y: Math.max(56, r.top - 8), words });
    };
    const later = (e: Event) => { if (!(e.target instanceof Element && e.target.closest(".tm-code-quote"))) setTimeout(look); };
    const gone = () => { if (window.getSelection()?.isCollapsed) setAt(null); };
    const off = () => setAt(null);
    window.addEventListener("pointerup", later);
    window.addEventListener("keyup", later);
    document.addEventListener("selectionchange", gone);
    window.addEventListener("scroll", off, { capture: true, passive: true });
    return () => {
      window.removeEventListener("pointerup", later);
      window.removeEventListener("keyup", later);
      document.removeEventListener("selectionchange", gone);
      window.removeEventListener("scroll", off, true);
    };
  }, [column]);
  if (!at) return null;
  return (
    <button type="button" className="tm-code-quote" style={{ left: at.x, top: at.y }} onPointerDown={(e) => e.preventDefault()} data-testid="code-quote"
      onClick={() => { onQuote(at.words); window.getSelection()?.removeAllRanges(); setAt(null); }}><TextQuote size={13} aria-hidden /> Quote</button>
  );
}

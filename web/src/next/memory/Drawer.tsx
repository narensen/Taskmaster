import type { CSSProperties } from "react";
import "./memory.css";

const CARDS = 26;
const COLOURS = ["#e8703a", "#2f8f57", "#6a4fd0", "#2f6bd8", "#c8324a", "#c99a1c"];

/** A drawer of index cards, oldest at the back. The ones a search found rise out of it. */
export function Drawer({ fill, found = [], busy = false }: { fill: number; found?: number[]; busy?: boolean }) {
  const here = Math.max(fill > 0 ? 3 : 0, Math.round(Math.min(1, fill) * CARDS));
  const up = new Map(found.map((at, rank) => [Math.min(here - 1, Math.floor(at * here)), rank] as const).reverse());
  return (
    <span className="tm-drawer" data-busy={busy || undefined} aria-hidden>
      <span className="tm-drawer-back" />
      <span className="tm-drawer-cards">
        {Array.from({ length: CARDS }, (_, n) => (
          <i key={n} data-in={n < here || undefined} data-up={up.has(n) || undefined} style={{ "--n": n, "--tab": (n * 7) % 5, "--rank": up.get(n) ?? 0, "--c": COLOURS[(n * 5) % COLOURS.length] } as CSSProperties}><b /></i>
        ))}
      </span>
      <span className="tm-drawer-front"><em /></span>
    </span>
  );
}

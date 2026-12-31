import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Check, Cloud, GitBranch, Plus, Search } from "lucide-react";
import { formatPosted } from "../store/humanize";
import { Grow } from "../motion/move";
import type { Branch, Branches } from "./codeApi";
import { says } from "./codeStore";

const SHOW = 60;

/** Finds a branch by a few letters. With `onCreate`, a name nobody has yet makes a new one. */
export function BranchMenu({ at, title, load, now, onPick, onCreate, onClose, foot }: {
  at: { x: number; y: number };
  title: string;
  load: () => Promise<Branches>;
  /** The one that is chosen, when it is not the one the folder is on. */
  now?: string | null;
  onPick: (branch: Branch) => void;
  onCreate?: (name: string) => void;
  onClose: () => void;
  /** Something else one can do about branches here. */
  foot?: { label: string; run: () => void };
}) {
  const box = useRef<HTMLDivElement>(null);
  const [all, setAll] = useState<Branches | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  useEffect(() => {
    let live = true;
    load().then((b) => live && setAll(b), (e) => live && setProblem(says(e, "The branches could not be read.")));
    return () => { live = false; };
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  const current = now ?? all?.now ?? null;
  const found = useMemo(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    const rank = (b: Branch) => (b.name === current ? 0 : b.name === all?.main ? 1 : 2);
    return (all?.items ?? []).filter((b) => words.every((w) => b.name.toLowerCase().includes(w))).sort((a, b) => rank(a) - rank(b)).slice(0, SHOW);
  }, [all, query, current]);
  // The way git wants a name: no spaces.
  const fresh = query.trim().replace(/\s+/g, "-");
  const makes = Boolean(onCreate && fresh && all && !all.items.some((b) => b.name === fresh));
  const count = found.length + (makes ? 1 : 0);

  const placed = useRef(false);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    if (!placed.current) { placed.current = true; el.showPopover?.(); el.querySelector("input")?.focus(); }
    el.style.left = `${Math.max(10, Math.min(at.x, window.innerWidth - el.offsetWidth - 10))}px`;
    // Above when there is no room below, and then it grows upwards.
    const up = at.y > window.innerHeight * 0.55;
    el.style.top = up ? "" : `${at.y}px`;
    el.style.bottom = up ? `${window.innerHeight - at.y + 34}px` : "";
  }, [at, all]);
  useEffect(() => {
    const outside = (e: Event) => { if (!box.current?.contains(e.target as Node)) onClose(); };
    window.addEventListener("pointerdown", outside, true);
    window.addEventListener("blur", onClose);
    return () => { window.removeEventListener("pointerdown", outside, true); window.removeEventListener("blur", onClose); };
  }, [onClose]);
  useEffect(() => { box.current?.querySelector(`[data-at="${active}"]`)?.scrollIntoView({ block: "nearest" }); }, [active]);

  const take = (i: number) => {
    const branch = found[i];
    if (!branch && !(makes && i === found.length)) return;
    onClose();
    if (branch) onPick(branch);
    else onCreate!(fresh);
  };
  return (
    <div ref={box} popover="manual" className="tm-pick-list tm-code-branches" role="dialog" aria-label={title} data-testid="code-branches"
      onKeyDown={(e) => {
        if (e.nativeEvent.isComposing) return;
        if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onClose(); }
        if (e.key === "Tab") onClose();
        if (e.key === "Enter") { e.preventDefault(); take(active); }
        if (e.key === "ArrowDown" || e.key === "ArrowUp") { e.preventDefault(); setActive((i) => Math.max(0, Math.min(count - 1, i + (e.key === "ArrowDown" ? 1 : -1)))); }
      }}>
      <Grow of={box} by={0.12} small={0.86} />
      <div className="tm-pick-find">
        <Search size={14} strokeWidth={1.8} aria-hidden />
        <input type="text" value={query} role="combobox" aria-expanded="true" aria-controls="code-branch-list" aria-activedescendant={count ? `code-branch-${active}` : undefined} aria-label={title} placeholder={onCreate ? "Find, or name a new one" : "Find a branch"} spellCheck={false} onChange={(e) => { setQuery(e.target.value); setActive(0); }} />
      </div>
      <div className="tm-pick-items" id="code-branch-list" role="listbox" aria-label={title}>
        {found.map((b, i) => (
          <div key={b.name} id={`code-branch-${i}`} data-at={i} role="option" aria-selected={b.name === current} className={`tm-pick-item ${i === active ? "is-active" : ""}`} onPointerMove={() => i !== active && setActive(i)} onClick={() => take(i)}>
            {b.name === current ? <Check size={14} strokeWidth={2.2} aria-hidden /> : b.remote ? <Cloud size={14} aria-hidden /> : <GitBranch size={14} aria-hidden />}
            <span className="tm-pick-label"><span className="tm-mono">{b.name}</span><small>{b.title}</small></span>
            <span className="tm-pick-note">{b.open_in ? "in another folder" : b.at ? formatPosted(Date.parse(b.at)) : ""}</span>
          </div>
        ))}
        {makes && <div id={`code-branch-${found.length}`} data-at={found.length} role="option" aria-selected={false} className={`tm-pick-item ${active === found.length ? "is-active" : ""}`} onPointerMove={() => setActive(found.length)} onClick={() => take(found.length)}><Plus size={14} aria-hidden /><span className="tm-pick-label">New branch <span className="tm-mono">{fresh}</span></span></div>}
        {!all && !problem && <div className="tm-pick-none">Reading…</div>}
        {problem && <div className="tm-pick-none" role="alert">{problem}</div>}
        {all && !count && <div className="tm-pick-none">{query ? "No branch is called that." : "There is no branch yet."}</div>}
      </div>
      {foot && <button type="button" className="tm-code-branch-foot" onClick={() => { onClose(); foot.run(); }}>{foot.label}</button>}
    </div>
  );
}

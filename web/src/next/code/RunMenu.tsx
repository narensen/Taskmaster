import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Pencil, Play, Plus, Trash2 } from "lucide-react";
import { Grow } from "../motion/move";
import { code, type Action, type Shell } from "./codeApi";
import { complain, says } from "./codeStore";
import { readRuns, useRuns } from "./runs";

type Draft = { id?: string; name: string; command: string; long: boolean; setup: boolean };

/** The commands of the project: its tests, its server, and what the person adds. */
export function RunMenu({ id, at, onRun, onClose }: { id: string; at: { right: number; y: number }; onRun: (terminal: Shell) => void; onClose: () => void }) {
  const box = useRef<HTMLDivElement>(null);
  const runs = useRuns(id, false);
  /** A command from a file of the repository, before its first run. */
  const [look, setLook] = useState<Action | null>(null);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [starting, setStarting] = useState<string | null>(null);
  useEffect(() => { void readRuns(id).catch((e) => setProblem(says(e, "The commands could not be read."))); }, [id]);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    el.showPopover?.();
    el.style.top = `${at.y}px`;
    el.style.left = `${Math.max(10, at.right - el.offsetWidth)}px`;
  }, [at]);
  useLayoutEffect(() => { box.current?.querySelector<HTMLElement>("[data-first]")?.focus(); }, [look, draft, Boolean(runs)]);
  useEffect(() => {
    const outside = (e: Event) => { if (!box.current?.contains(e.target as Node)) onClose(); };
    window.addEventListener("pointerdown", outside, true);
    return () => window.removeEventListener("pointerdown", outside, true);
  }, [onClose]);

  const run = async (a: Action) => {
    if (starting) return;
    if (!a.trusted && look !== a) return setLook(a);
    setStarting(a.id);
    try {
      const terminal = await code.runAction(id, a.id, a.hash);
      await readRuns(id);
      onClose();
      onRun(terminal);
    } catch (e) { setProblem(says(e, "It did not start.")); setLook(null); setStarting(null); void readRuns(id).catch(() => undefined); }
  };
  const save = async (d: Draft) => {
    try { await code.keepAction(id, d); await readRuns(id); setDraft(null); setProblem(null); } catch (e) { setProblem(says(e, "It could not be saved.")); }
  };
  const own = (a: Action) => a.source === "project_actions";
  return (
    <div ref={box} popover="manual" className="tm-pick-list tm-code-runmenu" role="dialog" aria-label="Run" data-testid="code-runmenu"
      onKeyDown={(e) => {
        if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); if (look || draft) { setLook(null); setDraft(null); } else onClose(); }
        if (e.key !== "ArrowDown" && e.key !== "ArrowUp" || look || draft) return;
        e.preventDefault();
        const rows = [...box.current!.querySelectorAll<HTMLElement>("[data-row]")];
        rows[(rows.indexOf(document.activeElement as HTMLElement) + (e.key === "ArrowDown" ? 1 : -1) + rows.length) % rows.length]?.focus();
      }}>
      <Grow of={box} by={0.12} small={0.86} />
      {problem && <p className="tm-code-runmenu-bad" role="alert">{problem}</p>}
      {look ? (
        <div className="tm-code-runlook">
          <p><b>{look.name}</b> comes from {look.source} in this project. It runs as you, in this thread’s folder.</p>
          <pre className="tm-mono">{look.command}</pre>
          <div><button type="button" className="tm-btn-subtle" onClick={() => setLook(null)}>Back</button><button type="button" className="tm-btn-accent" data-first="" disabled={starting !== null} onClick={() => void run(look)}><Play size={13} aria-hidden /> Run it</button></div>
          <small>It asks again when the command changes.</small>
        </div>
      ) : draft ? (
        <form className="tm-code-runlook" onSubmit={(e) => { e.preventDefault(); void save(draft); }}>
          <input className="tm-input" data-first="" value={draft.name} placeholder="Name, such as Lint" aria-label="Name" onChange={(e) => setDraft({ ...draft, name: e.target.value })} />
          <textarea className="tm-textarea tm-mono" rows={2} value={draft.command} placeholder="npm run lint" aria-label="Command" spellCheck={false} onChange={(e) => setDraft({ ...draft, command: e.target.value })} />
          <label><input type="checkbox" checked={draft.long} onChange={(e) => setDraft({ ...draft, long: e.target.checked })} /> Keeps running, like a server</label>
          <label><input type="checkbox" checked={draft.setup} onChange={(e) => setDraft({ ...draft, setup: e.target.checked })} /> Run by itself for each new branch</label>
          <div><button type="button" className="tm-btn-subtle" onClick={() => setDraft(null)}>Cancel</button><button type="submit" className="tm-btn-accent" disabled={!draft.name.trim() || !draft.command.trim()}>Save</button></div>
        </form>
      ) : (
        <>
          <div className="tm-pick-items">
            {!runs && !problem && <div className="tm-pick-none">Reading…</div>}
            {runs?.actions.map((a, i) => (
              <div key={a.id} className="tm-code-runrow">
                <button type="button" data-row="" data-first={i === 0 ? "" : undefined} disabled={starting !== null} onClick={() => void run(a)}>
                  <Play size={13} aria-hidden /><span><b>{a.name}</b><small className="tm-mono">{a.command}</small></span>
                </button>
                {own(a) && <><button type="button" className="tm-icon-btn" aria-label={`Change ${a.name}`} onClick={() => setDraft({ id: a.id, name: a.name, command: a.command, long: a.kind === "long_lived", setup: a.run_on_worktree_create })}><Pencil size={12} aria-hidden /></button>
                  <button type="button" className="tm-icon-btn" aria-label={`Remove ${a.name}`} onClick={() => void code.dropAction(id, a.id).then(() => readRuns(id), (e) => complain(e, "It could not be removed."))}><Trash2 size={12} aria-hidden /></button></>}
              </div>
            ))}
            {runs && !runs.actions.length && <div className="tm-pick-none">This project names no commands yet. Add its tests or its server.</div>}
          </div>
          <button type="button" className="tm-code-branch-foot" data-row="" data-first={runs && !runs.actions.length ? "" : undefined} onClick={() => setDraft({ name: "", command: "", long: false, setup: false })}><Plus size={13} aria-hidden /> Add a command</button>
        </>
      )}
    </div>
  );
}

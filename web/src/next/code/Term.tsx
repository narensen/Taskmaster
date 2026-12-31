import { useCallback, useEffect, useRef, useState } from "react";
import { AppWindow, Check, CircleX, Plus, RotateCw, Square, SquareTerminal, X } from "lucide-react";
import { api } from "../../api";
import { TerminalSession, type TerminalLink } from "../../terminal/Xterm";
import { code, type CodeThread, type Shell } from "./codeApi";
import { complain, says } from "./codeStore";
import { readRuns, useRuns } from "./runs";

/** The one that was in front, by thread. */
const front = new Map<string, string>();
const opening = new Map<string, Promise<string>>();
const openShell = (thread: string): Promise<string> => {
  let had = opening.get(thread);
  if (!had) {
    had = api.openTerminal(90, 24, { thread_id: thread }).then((t) => t.id).finally(() => opening.delete(thread));
    opening.set(thread, had);
  }
  return had;
};

/** The shells of a thread and the commands that run in it, each behind its tab. */
export function Term({ thread, want, onOpen, onPreview }: { thread: CodeThread; /** A terminal somebody asked for. */ want: { id: string } | null; onOpen: (path: string, line: number) => void; onPreview: (url: string) => void }) {
  const id = thread.id;
  const runs = useRuns(id, true);
  const [at, setAt] = useState<string | null>(() => want?.id ?? front.get(id) ?? null);
  const [problem, setProblem] = useState<string | null>(null);
  const [ended, setEnded] = useState<Set<string>>(() => new Set());
  const all = runs?.terminals ?? [];
  const now = all.find((t) => t.id === at) ?? all.at(-1);
  const go = useCallback((to: string) => { front.set(id, to); setAt(to); }, [id]);
  useEffect(() => { if (want) go(want.id); }, [want, go]);

  const fresh = useCallback(async () => {
    setProblem(null);
    try { const to = await openShell(id); await readRuns(id); go(to); } catch (e) { setProblem(says(e, "The terminal did not open.")); }
  }, [id, go]);
  // The first look at a thread's terminals opens one. When the last is closed by hand, nothing opens by itself.
  const first = useRef(false);
  useEffect(() => {
    if (!runs || first.current) return;
    first.current = true;
    void readRuns(id).then((r) => { if (!r.terminals.length) void fresh(); }, () => undefined);
  }, [runs, id, fresh]);

  const close = async (t: Shell) => {
    const i = all.indexOf(t);
    if (t.id === now?.id) { const next = all[i + 1] ?? all[i - 1]; if (next) go(next.id); }
    try { await api.closeTerminal(t.id); await readRuns(id); } catch (e) { complain(e, "It could not be closed."); }
  };
  const again = async (t: Shell) => {
    const action = runs?.actions.find((a) => a.id === t.action_id);
    if (!action) return void complain(null, "There is no such command any more.");
    try {
      const next = await code.runAction(id, action.id, action.hash);
      await api.closeTerminal(t.id).catch(() => undefined);
      await readRuns(id);
      go(next.id);
    } catch (e) { complain(e, "It did not start."); }
  };
  const link = (to: TerminalLink) => {
    if ("url" in to) return void window.open(to.url, "_blank", "noopener,noreferrer");
    onOpen(to.path.startsWith(`${thread.cwd}/`) ? to.path.slice(thread.cwd.length + 1) : to.path.replace(/^\.\//, ""), to.line);
  };
  const names = new Map<string, string>();
  let n = 0;
  for (const t of all) names.set(t.id, t.action_name ?? `Shell${++n > 1 ? ` ${n}` : ""}`);
  return (
    <div className="tm-code-terms" data-testid="code-terminal">
      <div className="tm-code-termtabs" role="tablist" aria-label="Terminals"
        onKeyDown={(e) => {
          if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
          const next = all[(all.indexOf(now!) + (e.key === "ArrowRight" ? 1 : -1) + all.length) % all.length];
          if (next) { go(next.id); e.currentTarget.querySelector<HTMLElement>(`[data-term="${next.id}"]`)?.focus(); }
        }}>
        {all.map((t) => (
          <span key={t.id} className="tm-code-termtab" data-on={t.id === now?.id || undefined}>
            <button type="button" role="tab" data-term={t.id} aria-selected={t.id === now?.id} tabIndex={t.id === now?.id ? 0 : -1} title={t.command ?? undefined} onClick={() => go(t.id)} onAuxClick={(e) => { if (e.button === 1) void close(t); }}>
              {t.kind === "shell" ? <SquareTerminal size={13} aria-hidden /> : t.alive ? <i className="tm-code-runs" aria-hidden /> : t.code === 0 ? <Check size={13} className="is-ok" aria-hidden /> : <CircleX size={13} className="is-bad" aria-hidden />}
              {names.get(t.id)}{t.kind !== "shell" && <span className="sr-only">{t.alive ? "running" : t.code === 0 ? "done" : "failed"}</span>}
            </button>
            <button type="button" className="tm-icon-btn" tabIndex={-1} aria-label={`Close ${names.get(t.id)}`} onClick={() => void close(t)}><X size={12} aria-hidden /></button>
          </span>
        ))}
        <button type="button" className="tm-icon-btn" aria-label="New shell" data-tip="New shell" onClick={() => void fresh()}><Plus size={14} aria-hidden /></button>
      </div>
      {now && now.kind !== "shell" && (
        <div className="tm-code-runbar">
          <code className="tm-mono" title={now.command ?? ""}>{now.command}</code>
          {now.ready_url && <button type="button" className="tm-btn-subtle" onClick={() => onPreview(now.ready_url!)}><AppWindow size={13} aria-hidden /> Look at it</button>}
          {now.alive ? <button type="button" className="tm-btn-subtle" onClick={() => void api.terminalInput(now.id, "\x03").catch(() => close(now))}><Square size={11} aria-hidden /> Stop</button>
            : <button type="button" className="tm-btn-subtle" onClick={() => void again(now)}><RotateCw size={13} aria-hidden /> Again</button>}
        </div>
      )}
      {/* `shell` is where the terminal's own theme reads its colours from. It is dark in both themes. */}
      <div className="tm-code-term shell">
        {problem && <p>{problem} <button type="button" className="tm-btn-text" onClick={() => void fresh()}>Try again</button></p>}
        {now && <TerminalSession key={now.id} id={now.id} active={!ended.has(now.id)} onLink={link} onExit={() => { setEnded((was) => new Set(was).add(now.id)); void readRuns(id).catch(() => undefined); }} />}
        {runs && !all.length && !problem && first.current && <p>No terminal is open. <button type="button" className="tm-btn-text" onClick={() => void fresh()}>Open one</button></p>}
        {now?.kind === "shell" && (!now.alive || ended.has(now.id)) && <p>The shell ended. <button type="button" className="tm-btn-text" onClick={() => void close(now).then(fresh)}>Start a new one</button></p>}
      </div>
    </div>
  );
}

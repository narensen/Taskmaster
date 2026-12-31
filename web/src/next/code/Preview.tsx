import { useEffect, useRef, useState } from "react";
import { ExternalLink, Monitor, RotateCw, Smartphone, Tablet, X } from "lucide-react";
import type { CodeThread } from "./codeApi";
import { useRuns } from "./runs";

const SIZES = [["Full width", Monitor, null], ["Tablet", Tablet, 768], ["Phone", Smartphone, 390]] as const;
/** Only a page of this computer is shown here. Anything else belongs in a browser. */
const local = (url: string) => { try { return new URL(url).origin !== location.origin && /^(localhost|127\.0\.0\.1|\[::1\]|0\.0\.0\.0)$/.test(new URL(url).hostname); } catch { return false; } };

/** The app the thread's server serves, beside the conversation. */
export function Preview({ thread, url, onClose }: { thread: CodeThread; url: string | null; onClose: () => void }) {
  const runs = useRuns(thread.id, true);
  const ready = runs?.terminals.findLast((t) => t.ready_url)?.ready_url ?? null;
  const start = url ?? ready;
  const [to, setTo] = useState(start);
  const [typed, setTyped] = useState(start ?? "");
  const [nth, setNth] = useState(0);
  const [width, setWidth] = useState<number | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  useEffect(() => { if (start) { setTo(start); setTyped(start); } }, [start]);
  const wasBusy = useRef(false);
  // A server without live reload shows the old page after the agent's change, so it is loaded again once when a message is done.
  const busy = thread.state === "working";
  useEffect(() => { if (wasBusy.current && !busy) setNth((n) => n + 1); wasBusy.current = busy; }, [busy]);
  const visit = () => {
    const next = /^https?:\/\//.test(typed) ? typed : `http://${/^\d+/.test(typed) ? `localhost:${typed}` : typed}`;
    if (!local(next)) return setProblem("Only a page of this computer is shown here.");
    setProblem(null);
    setTyped(next);
    setTo(next);
    setNth((n) => n + 1);
  };
  return (
    <>
      <header className="tm-page-head tm-code-side-head">
        <h3>Preview</h3>
        <span className="tm-code-gap" />
        {SIZES.map(([name, Icon, w]) => <button key={name} type="button" className="tm-icon-btn" aria-label={name} data-tip={name} aria-pressed={width === w} onClick={() => setWidth(w)}><Icon size={15} aria-hidden /></button>)}
        <button type="button" className="tm-icon-btn" aria-label="Close" onClick={onClose}><X size={16} aria-hidden /></button>
      </header>
      <form className="tm-code-address" onSubmit={(e) => { e.preventDefault(); visit(); }}>
        <button type="button" className="tm-icon-btn" aria-label="Load again" data-tip="Load again" disabled={!to} onClick={() => setNth((n) => n + 1)}><RotateCw size={14} aria-hidden /></button>
        <input className="tm-input tm-mono" value={typed} aria-label="Address" placeholder="localhost:5173" spellCheck={false} onChange={(e) => setTyped(e.target.value)} />
        {to && <a className="tm-icon-btn" href={to} target="_blank" rel="noreferrer" aria-label="Open in the browser" data-tip="Open in the browser"><ExternalLink size={14} aria-hidden /></a>}
      </form>
      {problem && <p className="tm-code-note tm-code-pad" data-bad role="alert">{problem}</p>}
      {to ? <div className="tm-code-preview" data-testid="code-preview"><iframe key={nth} src={to} title="The app" style={width ? { width } : undefined} sandbox="allow-scripts allow-same-origin allow-forms allow-popups allow-modals allow-downloads" /></div>
        : <p className="tm-code-quiet">Start the project’s server with Run, and it appears here.</p>}
    </>
  );
}

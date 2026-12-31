import { useCallback, useEffect, useRef, useState } from "react";
import { ExternalLink, Monitor, MousePointerClick, RotateCw, Smartphone, Tablet, X } from "lucide-react";
import { code, type CodeThread } from "./codeApi";
import { nameOf, notesOf, pointedFrom, setNotes, sourceOf, useNotes, type Note } from "./notes";
import { useRuns } from "./runs";

const SIZES = [["Full width", Monitor, null], ["Tablet", Tablet, 768], ["Phone", Smartphone, 390]] as const;
/** Only a page of this computer is shown here. Anything else belongs in a browser. */
const local = (url: string) => { try { return new URL(url).origin !== location.origin && /^(localhost|127\.0\.0\.1|\[::1\]|0\.0\.0\.0)$/.test(new URL(url).hostname); } catch { return false; } };
/** The same page at another origin. */
const moved = (url: string, origin: string) => { const u = new URL(url); return origin + u.pathname + u.search + u.hash; };
/** How long a page has to say that it can be pointed at. */
const PATIENCE = 8000;

/** What the frame shows. Through the glass it is the same page from an address of ours, which lets the person point at things. */
interface Shown { src: string; nth: number; glass: string | null }

/** The app the thread's server serves, beside the conversation. */
export function Preview({ thread, url, onDone, onClose }: { thread: CodeThread; url: string | null; /** Back to the message. */ onDone: () => void; onClose: () => void }) {
  const runs = useRuns(thread.id, true);
  const ready = runs?.terminals.findLast((t) => t.ready_url)?.ready_url ?? null;
  const start = url ?? ready;
  const [to, setTo] = useState(start);
  const [typed, setTyped] = useState(start ?? "");
  const [shown, setShown] = useState<Shown | null>(start ? { src: start, nth: 0, glass: null } : null);
  const [picking, setPicking] = useState(false);
  const [width, setWidth] = useState<number | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const frame = useRef<HTMLIFrameElement>(null);
  const nth = useRef(0);
  const answered = useRef(false);
  const pointed = useNotes(thread.id).filter((n) => n.page);
  const [latest, setLatest] = useState<string | null>(null);

  const now = useRef({ to, shown, picking });
  now.current = { to, shown, picking };
  const tell = useCallback((what: { pick?: boolean; show?: string | null }) => {
    const glass = now.current.shown?.glass;
    if (glass) frame.current?.contentWindow?.postMessage({ taskmaster: "look", ...what }, glass);
  }, []);

  const load = useCallback(async (next: string, glass: boolean) => {
    const mine = ++nth.current;
    answered.current = false;
    setProblem(null);
    setTo(next);
    if (!glass) { setPicking(false); setShown({ src: next, nth: mine, glass: null }); return; }
    try {
      const at = await code.look(thread.id, next);
      if (mine === nth.current) setShown({ src: at.url, nth: mine, glass: at.origin });
    } catch (e) {
      if (mine !== nth.current) return;
      setPicking(false);
      setProblem(e instanceof Error ? e.message : String(e));
    }
  }, [thread.id]);
  const again = useCallback(() => { const { to, shown } = now.current; if (to) void load(to, Boolean(shown?.glass)); }, [load]);

  const first = useRef(start);
  useEffect(() => { if (start && start !== first.current) { first.current = start; setTyped(start); void load(start, false); } }, [start, load]);
  const wasBusy = useRef(false);
  // A server without live reload shows the old page after the agent's change, so it is loaded again once when a message is done.
  const busy = thread.state === "working";
  useEffect(() => { if (wasBusy.current && !busy) again(); wasBusy.current = busy; }, [busy, again]);

  const visit = () => {
    const next = /^https?:\/\//.test(typed) ? typed : `http://${/^\d+/.test(typed) ? `localhost:${typed}` : typed}`;
    if (!local(next)) return setProblem("Only a page of this computer is shown here.");
    setTyped(next);
    void load(next, Boolean(shown?.glass) && Boolean(to) && new URL(next).origin === new URL(to!).origin);
  };

  const point = (on: boolean) => {
    setPicking(on);
    setProblem(null);
    if (!on) return tell({ pick: false });
    if (!shown?.glass || !answered.current) return to && void load(to, true);
    tell({ pick: true });
    frame.current?.focus();
  };
  // A page without our script, a picture or a text for example, would leave the person waiting.
  useEffect(() => {
    if (!picking || !shown?.glass) return;
    const t = setTimeout(() => { if (!answered.current) { setPicking(false); setProblem("Nothing on this page can be pointed at. It did not answer."); } }, PATIENCE);
    return () => clearTimeout(t);
  }, [picking, shown]);

  useEffect(() => {
    const hear = (e: MessageEvent) => {
      const { to, shown, picking } = now.current;
      if (!shown?.glass || !to || e.origin !== shown.glass || e.source !== frame.current?.contentWindow || e.data?.taskmaster !== "look") return;
      const real = (at: unknown) => { try { return new URL(String(at)).origin === shown.glass ? moved(String(at), new URL(to).origin) : null; } catch { return null; } };
      if (e.data.type === "hello") {
        answered.current = true;
        tell({ pick: picking });
        if (picking) frame.current?.focus();
      } else if (e.data.type === "here") {
        const at = real(e.data.url);
        if (at) { setTo(at); setTyped((had) => (had === to ? at : had)); }
      } else if (e.data.type === "stopped") setPicking(false);
      else if (e.data.type === "picked" && picking) {
        const page = pointedFrom(e.data, real(e.data.url) ?? to);
        if (!page) return;
        // The build names files as this computer does, and the agent works in the thread's folder.
        if (page.file?.startsWith(`${thread.cwd}/`)) page.file = page.file.slice(thread.cwd.length + 1);
        const id = crypto.randomUUID();
        setNotes(thread.id, [...notesOf(thread.id), { id, path: "", from: 0, to: 0, old: false, code: "", text: "", page }]);
        if (e.data.more !== true) setLatest(id);
      }
    };
    window.addEventListener("message", hear);
    return () => window.removeEventListener("message", hear);
  }, [tell, thread.id, thread.cwd]);
  useEffect(() => {
    if (!picking) return;
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); setPicking(false); tell({ pick: false }); } };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, [picking, tell]);

  const change = (id: string, text: string | null) => setNotes(thread.id, notesOf(thread.id).flatMap((n) => (n.id !== id ? [n] : text === null ? [] : [{ ...n, text }])));
  return (
    <>
      <header className="tm-page-head tm-code-side-head">
        <h3>Preview</h3>
        <span className="tm-code-gap" />
        {to && <button type="button" className="tm-icon-btn" aria-label="Point at something" data-tip={picking ? "Stop pointing" : "Point at something for the agent"} aria-pressed={picking} onClick={() => point(!picking)}><MousePointerClick size={15} aria-hidden /></button>}
        {SIZES.map(([name, Icon, w]) => <button key={name} type="button" className="tm-icon-btn" aria-label={name} data-tip={name} aria-pressed={width === w} onClick={() => setWidth(w)}><Icon size={15} aria-hidden /></button>)}
        <button type="button" className="tm-icon-btn" aria-label="Close" onClick={onClose}><X size={16} aria-hidden /></button>
      </header>
      <form className="tm-code-address" onSubmit={(e) => { e.preventDefault(); visit(); }}>
        <button type="button" className="tm-icon-btn" aria-label="Load again" data-tip="Load again" disabled={!to} onClick={again}><RotateCw size={14} aria-hidden /></button>
        <input className="tm-input tm-mono" value={typed} aria-label="Address" placeholder="localhost:5173" spellCheck={false} onChange={(e) => setTyped(e.target.value)} />
        {to && <a className="tm-icon-btn" href={to} target="_blank" rel="noreferrer" aria-label="Open in the browser" data-tip="Open in the browser"><ExternalLink size={14} aria-hidden /></a>}
      </form>
      {problem && <p className="tm-code-note tm-code-pad" data-bad role="alert">{problem}</p>}
      {picking ? <p className="tm-code-note tm-code-pad" role="status">Click what you mean. Shift-click takes more than one, the arrow keys move, Esc stops.</p>
        : shown?.glass && !problem && <p className="tm-code-note tm-code-pad">You see this page through Taskmaster. <button type="button" className="tm-btn-text" onClick={() => to && void load(to, false)}>Show it directly</button></p>}
      {shown ? <div className="tm-code-preview" data-testid="code-preview" data-picking={picking || undefined}><iframe ref={frame} key={shown.nth} src={shown.src} title="The app" style={width ? { width } : undefined} sandbox="allow-scripts allow-same-origin allow-forms allow-popups allow-modals allow-downloads" /></div>
        : <p className="tm-code-quiet">Start the project’s server with Run, and it appears here.</p>}
      {pointed.length > 0 && (
        <ul className="tm-code-pointed" data-testid="code-pointed">
          {pointed.map((n) => <PointedAt key={n.id} note={n} fresh={n.id === latest} onChange={(text) => change(n.id, text)} onShow={(on) => tell({ show: on ? n.page!.selector : null })} onDone={onDone} />)}
        </ul>
      )}
    </>
  );
}

function PointedAt({ note, fresh, onChange, onShow, onDone }: { note: Note; fresh: boolean; onChange: (text: string | null) => void; onShow: (on: boolean) => void; onDone: () => void }) {
  const page = note.page!;
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => { if (fresh) input.current?.focus(); }, [fresh]);
  return (
    <li onPointerEnter={() => onShow(true)} onPointerLeave={() => onShow(false)}>
      <div>
        <b title={page.selector}>{nameOf(page)}</b>
        <small className="tm-mono" title={sourceOf(page) ?? page.selector}>{sourceOf(page) ?? page.components[0] ?? page.selector}</small>
        <button type="button" className="tm-icon-btn" aria-label={`Take ${nameOf(page)} back`} onClick={() => { onShow(false); onChange(null); }}><X size={13} aria-hidden /></button>
      </div>
      <input ref={input} className="tm-input" value={note.text} aria-label={`What about ${nameOf(page)}?`} placeholder="What should change? Or say it in the message." onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => { if (e.key === "Enter" && !e.nativeEvent.isComposing) { e.preventDefault(); onDone(); } }} />
    </li>
  );
}

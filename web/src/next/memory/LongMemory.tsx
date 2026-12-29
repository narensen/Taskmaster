import { FileText, Folder, MessageCircle, Search, SquareCheckBig, Trash2, X } from "lucide-react";
import { useCallback, useDeferredValue, useEffect, useMemo, useState } from "react";
import { problem } from "../everyday/everydayApi";
import { InlineConfirm, SectionError, SettingSubsection } from "../settings/sectionShared";
import { sizeText } from "../ui/files";
import { FilePicker } from "../ui/FilePicker";
import { filesAreHere } from "../ui/filesHere";
import { Drawer } from "./Drawer";
import { longMemory, type MemoryHit, type MemoryStatus } from "./memoryApi";
import { PlaceChooser } from "./PlaceChooser";

const GB = 1024 ** 3;
const KINDS = [["", "Everything"], ["chat", "Chats"], ["job", "Jobs"], ["file", "Documents"]] as const;
const ICON = { chat: MessageCircle, job: SquareCheckBig, file: FileText };
const dateOf = (unix: number) => new Date(unix * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
const many = (n: number, one: string, more = `${one}s`) => `${n.toLocaleString()} ${n === 1 ? one : more}`;
const sourceOf = (h: MemoryHit) => (h.kind === "file" ? h.source : `${h.kind === "job" ? "Job" : "Chat"} with ${h.bot_name}`);

const COMMON = new Set("the and are for from has had have her him his how its our she that their them they this was were what when where which who why will with would you your did does much many about".split(" "));
const wordsOf = (query: string) => (query.toLowerCase().match(/[\p{L}\p{N}]{3,}/gu) ?? []).filter((w) => !COMMON.has(w));

/** The words of the question, marked where they stand. */
function Marked({ text, query }: { text: string; query: string }) {
  const words = wordsOf(query);
  if (!words.length) return text;
  const parts = text.split(new RegExp(`(?<![\\p{L}\\p{N}])((?:${words.map((w) => (w.length > 5 ? w.replace(/(ing|ed|s)$/, "") : w)).join("|")})\\p{L}{0,3})(?![\\p{L}\\p{N}])`, "giu"));
  return parts.map((p, n) => (n % 2 ? <mark key={n}>{p}</mark> : p));
}

/** The part of a passage that answers, not its first line. */
function cutTo(text: string, query: string): string {
  const flat = text.replace(/\*\*|`/g, "").replace(/\s+/g, " ").replace(/^Person: /, "");
  const words = wordsOf(query);
  const low = flat.toLowerCase();
  const at = words.reduce((best, w) => { const i = low.indexOf(w); return i >= 0 && w.length > best.w ? { i, w: w.length } : best; }, { i: 0, w: 0 }).i;
  const from = at > 110 ? flat.indexOf(" ", at - 90) + 1 : 0;
  return `${from ? "… " : ""}${flat.slice(from, from + 260)}${flat.length > from + 260 ? " …" : ""}`;
}

function Found({ hit, query, onGone }: { hit: MemoryHit; query: string; onGone: () => void }) {
  const [texts, setTexts] = useState<string[] | null>(null);
  const [asking, setAsking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const Icon = ICON[hit.kind];
  const open = () => (texts ? setTexts(null) : void longMemory.item(hit.item).then((r) => setTexts(r.texts), (e) => setError(problem(e, "It could not be opened."))));
  return (
    <li className="tm-found" data-open={texts ? "" : undefined} data-testid="memory-found">
      <button type="button" className="tm-found-open" aria-expanded={texts !== null} onClick={open}>
        <Icon size={16} strokeWidth={1.7} aria-hidden />
        <span>
          <strong>{hit.title || "Untitled"}</strong>
          <small>{sourceOf(hit)} · {dateOf(hit.at)}</small>
          {!texts && <span className="tm-found-text"><Marked text={cutTo(hit.text, query)} query={query} /></span>}
        </span>
      </button>
      <button type="button" className="tm-icon-btn" aria-label={`Forget ${hit.title}`} data-tip="Forget this" onClick={() => setAsking(true)}><Trash2 size={15} aria-hidden /></button>
      {texts && <div className="tm-found-all">{texts.map((t, n) => <p key={n}><Marked text={t} query={query} /></p>)}</div>}
      {error && <SectionError message={error} />}
      {asking && (
        <InlineConfirm
          prompt="Forget this for good?"
          confirmLabel="Forget"
          onCancel={() => setAsking(false)}
          onConfirm={() => void longMemory.forget(hit.item).then(onGone, (e) => { setAsking(false); setError(problem(e, "It could not be forgotten.")); })}
        />
      )}
    </li>
  );
}

function Look({ status, onFound }: { status: MemoryStatus; onFound: (at: number[]) => void }) {
  const [query, setQuery] = useState("");
  // Null until the person wants to browse: a long list would push the rest of the page away.
  const [kind, setKind] = useState<string | null>(null);
  const [hits, setHits] = useState<MemoryHit[] | null>(null);
  const [more, setMore] = useState(false);
  const [unlikely, setUnlikely] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const asked = useDeferredValue(query.trim());
  const oldest = status.counts?.oldest ?? 0;
  const size = status.counts ? status.counts.chats + status.counts.jobs + status.counts.files : 0;
  useEffect(() => {
    if (!asked && kind === null) { setHits(null); onFound([]); return; }
    let live = true;
    const wait = window.setTimeout(() => {
      void longMemory.search(asked, kind ?? "").then(({ hits: next }) => {
        if (!live) return;
        setHits(next);
        setUnlikely(false);
        setError(null);
        setMore(!asked && next.length === 30);
        const span = Math.max(1, Date.now() / 1000 - oldest);
        onFound(asked ? next.filter((h) => h.sure).slice(0, 4).map((h) => Math.min(0.999, Math.max(0, (h.at - oldest) / span))) : []);
      }, (e) => live && setError(problem(e, "The memory could not be searched.")));
    }, asked ? 180 : 0);
    return () => { live = false; window.clearTimeout(wait); };
  }, [asked, kind, oldest, size, onFound]);
  const likely = asked ? hits?.filter((h) => h.sure) : hits;
  const shown = likely?.length && !unlikely ? likely : hits;
  const older = () => void longMemory.search("", kind ?? "", hits!.at(-1)!.at).then(({ hits: next }) => { setHits([...hits!, ...next]); setMore(next.length === 30); }, () => undefined);
  return (
    <div className="tm-look">
      <label className="tm-look-box">
        <Search size={16} aria-hidden />
        <input type="search" className="tm-input" value={query} onChange={(e) => setQuery(e.target.value)} placeholder="What was the name of that dentist?" aria-label="Search everything your bots remember" data-testid="long-memory-search" />
        {query && <button type="button" className="tm-icon-btn" aria-label="Clear" onClick={() => setQuery("")}><X size={15} aria-hidden /></button>}
      </label>
      <div className="tm-ed-filter" role="group" aria-label="Show">
        {KINDS.map(([id, label]) => <button key={id} type="button" aria-pressed={kind === id || (!id && kind === null && Boolean(asked))} onClick={() => setKind(kind === id && !asked ? null : id)}>{label}</button>)}
      </div>
      {error && <SectionError message={error} />}
      {asked && hits?.length && !likely?.length ? <p className="tm-setting-desc" data-testid="long-memory-unsure">Nothing here surely answers that. The nearest are:</p> : null}
      {hits && shown && (shown.length ? (
        <ul className="tm-found-list">{shown.map((h) => <Found key={h.passage} hit={h} query={asked} onGone={() => setHits(hits.filter((o) => o.item !== h.item))} />)}</ul>
      ) : <p className="tm-setting-desc" data-testid="long-memory-none">{asked ? "Nothing about that is kept. Your bots will say so too." : "Nothing here yet."}</p>)}
      {hits && shown && shown.length < hits.length && <button type="button" className="tm-btn-text" onClick={() => setUnlikely(true)}>Show {hits.length - shown.length} less likely</button>}
      {more && <button type="button" className="tm-btn-text" onClick={older}>Show older</button>}
    </div>
  );
}

/** Everything that was ever said and done, on a disk the person chose. */
export function LongMemorySettings({ first }: { first: MemoryStatus }) {
  const [status, setStatus] = useState(first);
  const [found, setFound] = useState<number[]>([]);
  const [panel, setPanel] = useState<"" | "move" | "off" | "all">("");
  const [picking, setPicking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [changed, setChanged] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(() => void longMemory.status().then(setStatus, () => undefined), []);
  const c = status.counts;
  const working = Boolean(status.on && !status.away && (status.files_left > 0 || status.fetching?.state === "fetching" || (status.model && c && c.read < c.passages)));
  useEffect(() => {
    // It begins to read a moment after it was told to, and a chat can end while this is open.
    const timer = window.setInterval(load, working || changed ? 1500 : 15_000);
    const calm = changed ? window.setTimeout(() => setChanged(0), 12_000) : 0;
    return () => { window.clearInterval(timer); window.clearTimeout(calm); };
  }, [working, changed, load]);
  const act = async (what: () => Promise<MemoryStatus>, wrong: string) => {
    setBusy(true);
    setError(null);
    try {
      setStatus(await what());
      setChanged((n) => n + 1);
      setPanel("");
    } catch (e) {
      setError(problem(e, wrong));
    }
    setBusy(false);
  };
  const fill = useMemo(() => (c ? Math.min(1, 0.15 + Math.log10(1 + c.chats + c.jobs + c.files) / 4.5) : 0), [c]);

  if (!status.on) {
    return (
      <SettingSubsection title="Long memory" description="Every chat, job and document you allow, kept on your own disk and found again years later. A bot, and the AI it thinks with, only sees the few lines a question needs. Passwords are never kept.">
        <div className="tm-long is-off">
          <Drawer fill={0.12} />
          {filesAreHere() ? <PlaceChooser places={status.places ?? []} onDone={(next) => { setStatus(next); setChanged((n) => n + 1); }} /> : <p className="tm-setting-desc">Set this up on the computer your bots work on.</p>}
        </div>
      </SettingSubsection>
    );
  }
  const f = status.fetching;
  const here = filesAreHere();
  return (
    <SettingSubsection title="Long memory" description="Every chat, job and document you allow. Your bots look things up here and tell you where they found them.">
      <div className="tm-long" data-testid="long-memory">
        <div className="tm-long-head">
          <Drawer fill={fill} found={found} busy={working} />
          <div>
            {status.away ? <p className="tm-problem" role="alert">{status.away}</p> : c && (
              <>
                <p className="tm-long-count"><strong>{(c.chats + c.jobs + c.files).toLocaleString()}</strong> remembered</p>
                <p className="tm-setting-desc">{many(c.chats, "chat")}, {many(c.jobs, "job")}, {many(c.files, "document")}{c.oldest ? `, since ${dateOf(c.oldest)}` : ""}</p>
                <span className="tm-long-room"><i style={{ width: `${Math.min(100, Math.max(0.8, (c.bytes / (status.limit_gb * GB)) * 100))}%` }} /></span>
                <p className="tm-setting-desc">{sizeText(c.bytes)} of {status.limit_gb} GB in {status.place}</p>
              </>
            )}
          </div>
        </div>
        {status.full && <p className="tm-problem" role="alert">The space is used up, so nothing new is kept. Nothing old was thrown away. Give it more room or another drive.</p>}
        {status.trouble && <p className="tm-problem" role="alert">{status.trouble}</p>}
        {status.files_left > 0 && <p className="tm-setting-desc" role="status">Reading {many(status.files_left, "document")}…</p>}
        {c && !status.away && !status.model && (
          <div className="tm-long-model">
            <div>
              <strong>Also find what you put in other words</strong>
              <small>{f?.state === "fetching" ? `Downloading, ${sizeText(f.done)} of ${f.total ? sizeText(f.total) : "about 620 MB"}` : "Now it finds the words you used. A small model on this computer, about 620 MB, also finds what you meant."}</small>
              {f?.state === "failed" && <small className="is-bad">{f.error}</small>}
            </div>
            <button type="button" className="tm-btn-accent" disabled={f?.state === "fetching"} onClick={() => void longMemory.fetchModel().then(load, (e) => setError(problem(e, "The download did not start.")))}>{f?.state === "fetching" ? `${f.total ? Math.round((f.done / f.total) * 100) : 0}%` : "Get it"}</button>
          </div>
        )}
        {c && status.model && c.read < c.passages && <p className="tm-setting-desc" role="status">Learning what it all means: {Math.floor((c.read / c.passages) * 100)}%. You can search already.</p>}

        {c && !status.away && <Look status={status} onFound={setFound} />}

        <div className="tm-setting-group">
          {status.folders.map((folder) => (
            <div key={folder} className="tm-setting-row">
              <div className="tm-setting-copy"><span className="tm-setting-label"><Folder size={15} aria-hidden />{folder}</span><p className="tm-setting-desc">Its documents are read, and read again when they change</p></div>
              <button type="button" className="tm-btn-text" disabled={busy} onClick={() => void act(() => longMemory.change({ remove_folder: folder }), "That folder could not be let go.")}>Stop reading</button>
            </div>
          ))}
          {here && !status.away && (
            <div className="tm-setting-row">
              <div className="tm-setting-copy"><span className="tm-setting-label">Documents</span><p className="tm-setting-desc">PDF, Word, PowerPoint, Excel, text and web pages in a folder you choose</p></div>
              <button type="button" className="tm-btn-subtle" disabled={busy} onClick={() => setPicking(true)} data-testid="memory-add-folder">Add a folder</button>
            </div>
          )}
          <div className="tm-setting-row">
            <div className="tm-setting-copy"><span className="tm-setting-label">Place and space</span></div>
            <div className="tm-setting-actions">
              {here && <button type="button" className="tm-btn-text" onClick={() => setPanel(panel === "move" ? "" : "move")}>Change</button>}
              <button type="button" className="tm-btn-text" onClick={() => setPanel("off")}>Turn off</button>
              <button type="button" className="tm-btn-text is-danger" disabled={Boolean(status.away)} onClick={() => setPanel("all")}>Forget everything</button>
            </div>
          </div>
        </div>
        {panel === "move" && <Move status={status} onDone={(next) => { setStatus(next); setPanel(""); }} />}
        {panel === "off" && <InlineConfirm prompt={`Stop remembering? What is kept stays in ${status.place}, and comes back when you choose that place again.`} confirmLabel="Turn off" busy={busy} onConfirm={() => void act(() => longMemory.change({ off: true }), "It could not be turned off.")} onCancel={() => setPanel("")} />}
        {panel === "all" && <InlineConfirm prompt="Forget every chat, job and document in here? This cannot be undone. The documents themselves stay." confirmLabel="Forget everything" busy={busy} onConfirm={() => void act(longMemory.forgetAll, "It could not be forgotten.")} onCancel={() => setPanel("")} />}
        {error && <SectionError message={error} />}
        {picking && <FilePicker title="Which documents may your bots read?" action="Read this folder" onFolder={(path) => { setPicking(false); void act(() => longMemory.change({ add_folder: path }), "That folder could not be read."); }} onClose={() => setPicking(false)} />}
      </div>
    </SettingSubsection>
  );
}

function Move({ status, onDone }: { status: MemoryStatus; onDone: (next: MemoryStatus) => void }) {
  const now = { path: status.place, name: "Where it is now" };
  const same = status.places?.filter((p) => status.place.startsWith(p.path)).sort((a, b) => b.path.length - a.path.length)[0];
  const places = (status.places ?? []).filter((p) => p !== same);
  return <PlaceChooser places={[{ ...now, free: (same?.free ?? 0) + (status.counts?.bytes ?? 0), total: same?.total ?? 1 }, ...places]} action="Use this" onDone={onDone} />;
}

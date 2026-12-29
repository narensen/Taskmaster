import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { Check, ChevronRight, Clock, Download, Eye, EyeOff, FileText, Film, HardDrive, House, Image, LayoutGrid, List, Monitor, Music, Search, X } from "lucide-react";
import { api, type BrowseEntry, type BrowseFolder } from "../../api";
import { Grow } from "../motion/move";
import { Select } from "./Select";
import { arrange, crumbs, extOf, kindOf, mayHavePicture, sizeText, whenText, type SortBy } from "./files";
import "./file-picker.css";

const RECENT = "recent:";
const KEEP = "taskmaster.next.files";
const ICONS: Record<string, typeof House> = { home: House, desktop: Monitor, downloads: Download, documents: FileText, pictures: Image, videos: Film, music: Music, drive: HardDrive };
const SORTS = [
  { value: "new", label: "Newest first" },
  { value: "name", label: "Name" },
  { value: "size", label: "Largest first" },
];

interface Kept { path?: string; list?: boolean; sort?: SortBy }
function kept(): Kept {
  try {
    return JSON.parse(localStorage.getItem(KEEP) ?? "{}") as Kept;
  } catch {
    return {};
  }
}
function keep(next: Kept) {
  try {
    localStorage.setItem(KEEP, JSON.stringify({ ...kept(), ...next }));
  } catch {
    // Kept for this visit only.
  }
}

/** Small pictures, asked for only when a tile comes into view and four at a time. They live as long as the window. */
class Pictures {
  private readonly urls = new Map<string, string | null>();
  private readonly waiting = new Map<Element, { path: string; put: (url: string) => void }>();
  private queue: { path: string; put: (url: string) => void }[] = [];
  private busy = 0;
  private done = false;
  private readonly seen = new IntersectionObserver((all) => {
    for (const e of all) {
      const job = this.waiting.get(e.target);
      if (!e.isIntersecting || !job) continue;
      this.drop(e.target);
      this.queue.push(job);
    }
    this.next();
  }, { rootMargin: "160px" });

  watch(el: Element, path: string, put: (url: string) => void) {
    const had = this.urls.get(path);
    if (had) return put(had);
    if (had === null) return;
    this.waiting.set(el, { path, put });
    this.seen.observe(el);
  }
  drop(el: Element) {
    this.waiting.delete(el);
    this.seen.unobserve(el);
  }
  private next() {
    while (!this.done && this.busy < 4 && this.queue.length) {
      const job = this.queue.shift()!;
      this.busy++;
      void api.browseThumb(job.path).catch(() => null).then((blob) => {
        this.busy--;
        if (this.done) return;
        const url = blob && URL.createObjectURL(blob);
        this.urls.set(job.path, url);
        if (url) job.put(url);
        this.next();
      });
    }
  }
  forget() { this.queue = []; }
  dispose() {
    this.done = true;
    this.seen.disconnect();
    for (const url of this.urls.values()) if (url) URL.revokeObjectURL(url);
  }
}

const FolderArt = memo(function FolderArt() {
  return (
    <svg className="tm-fp-folder-art" viewBox="0 0 40 32" aria-hidden>
      <path className="is-back" d="M3 6.5A3.5 3.5 0 0 1 6.5 3h7.2c1 0 2 .4 2.6 1.2L18 6h15.5A3.5 3.5 0 0 1 37 9.5V24H3z" />
      <path className="is-front" d="M2 13.5A3.5 3.5 0 0 1 5.5 10h29a3.5 3.5 0 0 1 3.5 3.5l-1 12a3.5 3.5 0 0 1-3.5 3.5h-27A3.5 3.5 0 0 1 3 25.5z" />
    </svg>
  );
});

const FileTile = memo(function FileTile({ entry, picked, tooBig, pictures, onPick, onTake }: {
  entry: BrowseEntry;
  picked: boolean;
  tooBig: boolean;
  pictures: Pictures;
  onPick: (entry: BrowseEntry) => void;
  onTake: (entry: BrowseEntry) => void;
}) {
  const ref = useRef<HTMLButtonElement>(null);
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    const el = ref.current;
    if (!el || !mayHavePicture(entry.name)) return;
    pictures.watch(el, entry.path, setUrl);
    return () => pictures.drop(el);
  }, [entry, pictures]);
  return (
    <button
      ref={ref}
      type="button"
      className={`tm-fp-file ${picked ? "is-picked" : ""}`}
      aria-pressed={picked}
      disabled={tooBig}
      data-item
      data-testid="file-picker-file"
      onClick={() => onPick(entry)}
      onDoubleClick={() => onTake(entry)}
    >
      <span className="tm-fp-face">
        {url ? <img src={url} alt="" draggable={false} decoding="async" /> : (
          <span className="tm-fp-sheet" data-kind={kindOf(entry.name)}><span>{extOf(entry.name) || "file"}</span></span>
        )}
        <span className="tm-fp-check"><Check size={13} strokeWidth={3} aria-hidden /></span>
      </span>
      <span className="tm-fp-name">{entry.name}</span>
      <span className="tm-fp-when tm-tabular">{whenText(entry.modified)}</span>
      <span className="tm-fp-size tm-tabular">{tooBig ? "Too large" : sizeText(entry.size)}</span>
    </button>
  );
});

/** The app's own window for choosing files on this computer. */
export function FilePicker({ title, action, multiple = false, accept, maxBytes = Infinity, onPick, onFolder, onClose, onSystem }: {
  title: string;
  /** The verb on the button, such as "Attach". */
  action: string;
  multiple?: boolean;
  /** File endings without the dot. Everything when left out. */
  accept?: string[];
  maxBytes?: number;
  onPick?: (entries: BrowseEntry[]) => void;
  /** Takes the open folder instead of files. */
  onFolder?: (path: string) => void;
  onClose: () => void;
  /** Opens the system's window instead, offered when this one cannot read the computer. */
  onSystem?: () => void;
}) {
  const box = useRef<HTMLDialogElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const find = useRef<HTMLInputElement>(null);
  const [start] = useState(kept);
  const [folder, setFolder] = useState<BrowseFolder | null>(null);
  const [asked, setAsked] = useState(onFolder ? "~" : start.path ?? RECENT);
  const [error, setError] = useState<string | null>(null);
  const [hidden, setHidden] = useState(false);
  const [list, setList] = useState(start.list ?? false);
  const [sort, setSort] = useState<SortBy>(start.sort ?? "new");
  const [query, setQuery] = useState("");
  const [picked, setPicked] = useState<Map<string, BrowseEntry>>(new Map());
  const [pictures, setPictures] = useState<Pictures | null>(null);

  useEffect(() => {
    const p = new Pictures();
    setPictures(p);
    return () => p.dispose();
  }, []);
  useLayoutEffect(() => {
    const el = box.current;
    if (el && !el.open) el.showModal();
    find.current?.focus();
  }, []);
  // Closed only after its last look has been taken.
  useEffect(() => {
    const el = box.current;
    return () => el?.close();
  }, []);

  useEffect(() => {
    let live = true;
    pictures?.forget();
    api.browse(asked, hidden).then(
      (next) => {
        if (!live) return;
        // Nothing used lately: the home folder says more than an empty list.
        if (asked === RECENT && !next.entries.length && !folder) return setAsked("~");
        setFolder(next);
        setError(null);
        body.current?.scrollTo({ top: 0 });
      },
      (err: unknown) => {
        if (!live) return;
        if (!folder && asked !== RECENT) return setAsked(RECENT);
        setError(err instanceof Error ? err.message : "This folder could not be opened.");
      },
    );
    return () => { live = false; };
    // Only a new place or the hidden switch reads the disk again.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [asked, hidden]);

  const go = useCallback((path: string) => {
    setQuery("");
    setAsked(path);
    keep({ path });
    find.current?.focus({ preventScroll: true });
  }, []);
  const isRecent = folder !== null && !folder.path;
  const shown = useMemo(() => {
    const all = folder?.entries ?? [];
    return arrange(all.filter((e) => e.dir || (!onFolder && (!accept || accept.includes(extOf(e.name))))), query, sort);
  }, [folder, accept, onFolder, query, sort]);
  const chosen = [...picked.values()];

  const pick = useCallback((entry: BrowseEntry) => setPicked((was) => {
    const next = new Map(multiple ? was : []);
    if (was.has(entry.path)) next.delete(entry.path);
    else next.set(entry.path, entry);
    return next;
  }), [multiple]);
  const pickedRef = useRef(picked);
  pickedRef.current = picked;
  const take = useCallback((entry: BrowseEntry) => {
    onPick?.([...new Map(multiple ? pickedRef.current : []).set(entry.path, entry).values()]);
  }, [multiple, onPick]);

  const onKeyDown = (e: KeyboardEvent) => {
    const inBox = e.target === find.current;
    if (e.key === "Backspace" && (!inBox || !query) && folder?.parent) {
      e.preventDefault();
      return go(folder.parent);
    }
    if (e.key === "Enter" && inBox) {
      e.preventDefault();
      if (picked.size && !query) return onPick?.(chosen);
      const first = shown.files.find((f) => f.size <= maxBytes);
      if (shown.folders[0] && query) return go(shown.folders[0].path);
      if (first && query) pick(first);
      return;
    }
    if (!e.key.startsWith("Arrow") || (inBox && e.key !== "ArrowDown")) return;
    const items = [...(body.current?.querySelectorAll<HTMLElement>("[data-item]:not(:disabled)") ?? [])];
    const at = items.indexOf(document.activeElement as HTMLElement);
    if (at < 0 && !inBox) return;
    e.preventDefault();
    if (inBox) return items[0]?.focus();
    const here = items[at]!.getBoundingClientRect();
    const down = e.key === "ArrowDown";
    let to: HTMLElement | undefined;
    if (e.key === "ArrowLeft") to = items[at - 1];
    else if (e.key === "ArrowRight") to = items[at + 1];
    else {
      // The nearest one in the next row, whatever the width of the window.
      const rest = down ? items.slice(at + 1) : items.slice(0, at).reverse();
      const row = rest.map((el) => ({ el, r: el.getBoundingClientRect() })).filter(({ r }) => (down ? r.top >= here.bottom - 4 : r.bottom <= here.top + 4)).slice(0, 12);
      const top = row[0]?.r.top;
      to = row.filter(({ r }) => Math.abs(r.top - top!) < 4).sort((a, b) => Math.abs(a.r.left - here.left) - Math.abs(b.r.left - here.left))[0]?.el;
      if (!to && !down) return find.current?.focus();
    }
    to?.focus();
  };

  const trail = folder?.path ? crumbs(folder.path, folder.home) : [];
  const total = chosen.reduce((n, e) => n + e.size, 0);
  return (
    <dialog
      ref={box}
      className="tm-fp"
      aria-label={title}
      data-testid="file-picker"
      onCancel={(e) => { e.preventDefault(); onClose(); }}
      onPointerDown={(e) => { if (e.target === box.current) onClose(); }}
      onKeyDown={onKeyDown}
    >
      <Grow of={box} small={0.8} dim={() => getComputedStyle(box.current!, "::backdrop").backgroundColor} />
      <div className="tm-fp-frame">
        <nav className="tm-fp-places" aria-label="Places">
          <h2>{title}</h2>
          <button type="button" className={isRecent ? "is-current" : ""} aria-current={isRecent || undefined} onClick={() => go(RECENT)}>
            <Clock size={16} strokeWidth={1.8} aria-hidden /><span>Recent</span>
          </button>
          {folder?.places.map((p) => {
            const Icon = ICONS[p.id] ?? HardDrive;
            const here = folder.path === p.path;
            return (
              <button key={p.path} type="button" className={here ? "is-current" : ""} aria-current={here || undefined} onClick={() => go(p.path)}>
                <Icon size={16} strokeWidth={1.8} aria-hidden /><span>{p.name}</span>
              </button>
            );
          })}
        </nav>

        <section className="tm-fp-main">
          <header className="tm-fp-head">
            <div className="tm-fp-trail">
              {isRecent && <span className="tm-fp-here">Recent files</span>}
              {trail.map((c, i) => (
                <span key={c.path}>
                  {i > 0 && <ChevronRight size={14} aria-hidden />}
                  <button type="button" className={i === trail.length - 1 ? "tm-fp-here" : ""} onClick={() => go(c.path)}>{c.name}</button>
                </span>
              ))}
            </div>
            <button type="button" className="tm-icon-btn" aria-label="Close" data-tip="Close" data-keys="Esc" onClick={onClose}><X size={16} aria-hidden /></button>
          </header>
          <div className="tm-fp-tools">
            <label className="tm-fp-find">
              <Search size={15} strokeWidth={1.8} aria-hidden />
              <input ref={find} value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Find here" aria-label="Find a file here" />
            </label>
            <Select className="tm-fp-sort" aria-label="Sort files" value={sort} options={SORTS} onChange={(v) => { setSort(v as SortBy); keep({ sort: v as SortBy }); }} />
            <button type="button" className="tm-icon-btn" aria-pressed={hidden} aria-label={hidden ? "Hide hidden files" : "Show hidden files"} data-tip={hidden ? "Hide hidden files" : "Show hidden files"} onClick={() => setHidden(!hidden)}>
              {hidden ? <Eye size={16} aria-hidden /> : <EyeOff size={16} aria-hidden />}
            </button>
            <button type="button" className="tm-icon-btn" aria-label={list ? "Show as pictures" : "Show as a list"} data-tip={list ? "Show as pictures" : "Show as a list"} onClick={() => { setList(!list); keep({ list: !list }); }}>
              {list ? <LayoutGrid size={16} aria-hidden /> : <List size={16} aria-hidden />}
            </button>
          </div>

          <div ref={body} className={`tm-fp-body ${list ? "is-list" : ""}`} data-testid="file-picker-body">
            {error && (
              <div className="tm-fp-note" role="alert">
                <p>{error}</p>
                {onSystem && <button type="button" className="tm-btn-subtle" onClick={onSystem}>Use the system window</button>}
              </div>
            )}
            {!error && folder && (
              <>
                {shown.folders.length > 0 && (
                  <div className="tm-fp-folders">
                    {shown.folders.map((f) => (
                      <button key={f.path} type="button" className="tm-fp-folder" data-item data-testid="file-picker-folder" onClick={() => go(f.path)}>
                        <FolderArt /><span>{f.name}</span>
                      </button>
                    ))}
                  </div>
                )}
                {pictures && shown.files.length > 0 && (
                  <div className="tm-fp-files">
                    {shown.files.map((f) => (
                      <FileTile key={f.path} entry={f} picked={picked.has(f.path)} tooBig={f.size > maxBytes} pictures={pictures} onPick={pick} onTake={take} />
                    ))}
                  </div>
                )}
                {!shown.folders.length && !shown.files.length && (
                  <div className="tm-fp-note">
                    <p>{query.trim() ? `Nothing here is called “${query.trim()}”.` : onFolder ? "No folders in here." : isRecent ? "No recent files." : accept ? `No .${accept.join(" or .")} files here.` : "This folder is empty."}</p>
                  </div>
                )}
                {folder.cut && <p className="tm-fp-cut">Only the newest {folder.entries.length.toLocaleString()} are shown. Find works on these.</p>}
              </>
            )}
          </div>

          <footer className="tm-fp-foot">
            <p aria-live="polite">
              {onFolder ? (trail.at(-1)?.name ?? "Open a folder") : chosen.length === 0 ? (multiple ? "Choose one or more files" : "Choose a file") : chosen.length === 1 ? chosen[0]!.name : `${chosen.length} files, ${sizeText(total)}`}
            </p>
            {chosen.length > 1 && <button type="button" className="tm-btn-text" onClick={() => setPicked(new Map())}>Clear</button>}
            <button type="button" className="tm-btn-subtle" onClick={onClose}>Cancel</button>
            <button type="button" className="tm-btn-accent" disabled={onFolder ? !folder?.path : !chosen.length} data-testid="file-picker-take" onClick={() => (onFolder ? onFolder(folder!.path) : onPick?.(chosen))}>
              {chosen.length > 1 ? `${action} ${chosen.length} files` : action}
            </button>
          </footer>
        </section>
      </div>
    </dialog>
  );
}

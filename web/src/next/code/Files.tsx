import { memo, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { ArrowLeft, BookOpen, ChevronRight, ExternalLink, FileCode2, FileText, MessageSquarePlus, Search, X } from "lucide-react";
import { openLinkedFile } from "../../fileLinks";
import { server, token } from "../../api";
import { NextMarkdown } from "../ui/NextMarkdown";
import { MOD } from "../../desktop";
import { code, type CodeThread, type FileRead, type Place, type TreeItem } from "./codeApi";
import { complain, says } from "./codeStore";
import { Copy } from "./Copy";
import { Writing } from "./DiffLines";
import { Editor } from "./Editor";
import { openInEditor, useEditor } from "./outside";
import { FindBar } from "./FindBar";
import { notesOf, setNotes } from "./notes";
import { isPicture } from "./pictures";
import { fileName } from "./TurnView";

/** Folders that stand open, for each project folder, as long as the app runs. */
const opened = new Map<string, Set<string>>();

const EDIT = "taskmaster.code.edit.v1:";
interface Edit { text: string; was: string }
/** What was typed and not saved. It is there again, also after the app was closed. */
const edits = {
  key: (cwd: string, path: string) => `${EDIT}${cwd}/${path}`,
  get(cwd: string, path: string): Edit | null {
    try { return JSON.parse(localStorage.getItem(this.key(cwd, path)) ?? "null") as Edit | null; } catch { return null; }
  },
  put(cwd: string, path: string, edit: Edit | null) {
    try { if (edit) localStorage.setItem(this.key(cwd, path), JSON.stringify(edit)); else localStorage.removeItem(this.key(cwd, path)); } catch { /* A private window forgets. */ }
  },
};

export interface Open { path: string; line: { n: number; at: number } | null }

/** The project's files: found by name, browsed, read, and changed by hand. */
export function Files({ thread, open, onOpen, onClose }: { thread: CodeThread; open: Open | null; onOpen: (path: string | null, line?: number) => void; onClose: () => void }) {
  return (
    <>
      {open ? <File key={open.path} thread={thread} open={open} onBack={() => onOpen(null)} onClose={onClose} /> : <Browse thread={thread} onOpen={onOpen} onClose={onClose} />}
    </>
  );
}

function Browse({ thread, onOpen, onClose }: { thread: CodeThread; onOpen: (path: string, line?: number) => void; onClose: () => void }) {
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<Place[]>([]);
  const [active, setActive] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const asked = query.trim();
  /** Enter was pressed before the answer came: the first one is opened when it does. */
  const hurry = useRef(false);
  const [about, setAbout] = useState("");
  useLayoutEffect(() => { input.current?.focus(); }, []);
  const pick = (hit: Place) => onOpen(hit.path, fileName(hit.path).toLowerCase().includes(asked.toLowerCase()) ? undefined : hit.names[0]?.[1]);
  useEffect(() => {
    if (!asked) return setFound([]);
    let live = true;
    const timer = window.setTimeout(() => code.mention(thread.cwd, asked).then((all) => { if (!live) return; setFound(all); setActive(0); setAbout(asked); if (hurry.current && all[0]) pick(all[0]); hurry.current = false; }, () => live && setFound([])), 70);
    return () => { live = false; window.clearTimeout(timer); };
  }, [asked, thread.cwd]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <>
      <header className="tm-page-head tm-code-side-head">
        <h3>Files</h3>
        <button type="button" className="tm-icon-btn" aria-label="Close" onClick={onClose}><X size={16} aria-hidden /></button>
      </header>
      <label className="tm-code-find tm-code-filefind"><Search size={14} aria-hidden />
        <input ref={input} value={query} onChange={(e) => { hurry.current = false; setQuery(e.target.value); }} placeholder="A file, or a name in the code" aria-label="Find a file" role="combobox" aria-expanded={found.length > 0} aria-controls="code-files-found" aria-activedescendant={found[active] ? `code-found-${active}` : undefined}
          onKeyDown={(e) => {
            const to = { ArrowDown: active + 1, ArrowUp: active - 1 }[e.key];
            if (to !== undefined && found.length) { e.preventDefault(); setActive((to + found.length) % found.length); }
            if (e.key === "Enter" && asked) { e.preventDefault(); if (about !== asked) hurry.current = true; else if (found[active]) pick(found[active]!); }
            if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); if (query) setQuery(""); else onClose(); }
          }} />
      </label>
      {asked ? (
        <div className="tm-code-found" role="listbox" id="code-files-found" aria-label="Files found">
          {found.map((hit, i) => (
            <button key={hit.path} id={`code-found-${i}`} type="button" role="option" tabIndex={-1} aria-selected={i === active} onPointerMove={() => i !== active && setActive(i)} onClick={() => pick(hit)}>
              {hit.names.length ? <FileCode2 size={14} aria-hidden /> : <FileText size={14} aria-hidden />}<span>{fileName(hit.path)}</span><small className="tm-mono">{hit.names.length ? hit.names.slice(0, 2).map(([n]) => n).join(", ") : hit.path.split("/").slice(0, -1).join("/")}</small>
            </button>
          ))}
          {!found.length && <p className="tm-code-quiet">Nothing has that name.</p>}
        </div>
      ) : <div className="tm-code-tree" role="tree" aria-label="Files" onKeyDown={walk}><Folder thread={thread} path="" depth={0} onOpen={onOpen} /></div>}
    </>
  );
}

/** Up and down go through what is shown. Left and right close and open. */
function walk(e: React.KeyboardEvent<HTMLElement>) {
  if (!["ArrowDown", "ArrowUp", "ArrowLeft", "ArrowRight"].includes(e.key)) return;
  const all = [...e.currentTarget.querySelectorAll<HTMLElement>("[role=treeitem]")];
  const at = all.indexOf(document.activeElement as HTMLElement);
  if (at < 0) return;
  e.preventDefault();
  if (e.key === "ArrowDown" || e.key === "ArrowUp") return all[at + (e.key === "ArrowDown" ? 1 : -1)]?.focus();
  const is = all[at]!.getAttribute("aria-expanded");
  if (is === String(e.key === "ArrowLeft")) return all[at]!.click();
  if (e.key === "ArrowLeft") all.slice(0, at).findLast((r) => Number(r.ariaLevel) < Number(all[at]!.ariaLevel))?.focus();
}

const Folder = memo(function Folder({ thread, path, depth, onOpen }: { thread: CodeThread; path: string; depth: number; onOpen: (path: string) => void }) {
  const [had, setHad] = useState<{ items: TreeItem[]; cut: boolean } | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [, again] = useState(0);
  const { id, cwd } = thread;
  const mine = opened.get(cwd) ?? new Set<string>();
  opened.set(cwd, mine);
  const busy = thread.state === "working" || thread.state === "asking";
  useEffect(() => {
    let live = true;
    code.tree(id, path).then((l) => { if (live) { setHad(l); setProblem(null); } }, (e) => live && setProblem(says(e, "This folder could not be read.")));
    return () => { live = false; };
  }, [id, path, busy]);
  if (problem) return <p className="tm-code-quiet">{problem}</p>;
  return had && (
    <div role="group">
      {had.items.map((item) => {
        const at = path ? `${path}/${item.name}` : item.name;
        const open = item.dir && mine.has(at);
        return (
          <div key={item.name}>
            <button type="button" role="treeitem" data-file={item.dir ? undefined : at} aria-level={depth + 1} aria-expanded={item.dir ? open : undefined} data-ignored={item.ignored || undefined} style={{ paddingLeft: 10 + depth * 15 }}
              onClick={() => { if (!item.dir) return onOpen(at); if (open) mine.delete(at); else mine.add(at); again((n) => n + 1); }}>
              {item.dir ? <ChevronRight size={13} className="tm-code-turnable" aria-hidden /> : <i />}<span>{item.name}</span>
              {!item.dir && edits.get(cwd, at) && <em>Not saved</em>}
            </button>
            {open && <Folder thread={thread} path={at} depth={depth + 1} onOpen={onOpen} />}
          </div>
        );
      })}
      {had.cut && <p className="tm-code-quiet">There is more in this folder than can be shown.</p>}
      {!had.items.length && depth === 0 && <p className="tm-code-quiet">The folder is empty.</p>}
    </div>
  );
});

function File({ thread, open, onBack, onClose }: { thread: CodeThread; open: Open; onBack: () => void; onClose: () => void }) {
  const { id, cwd } = thread;
  const { path } = open;
  const picture = isPicture(path);
  const reads = /\.(md|markdown)$/i.test(path);
  const [file, setFile] = useState<FileRead | null>(null);
  const [edit, setEdit] = useState<Edit | null>(() => edits.get(cwd, path));
  const [problem, setProblem] = useState<string | null>(null);
  const [asPage, setAsPage] = useState(reads && !open.line && !edits.get(cwd, path));
  const [saving, setSaving] = useState(false);
  const [finding, setFinding] = useState(false);
  const [marked, setMarked] = useState<{ from: number; to: number } | null>(null);
  const [noting, setNoting] = useState<{ from: number; to: number } | null>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const busy = thread.state === "working" || thread.state === "asking";

  // Read again when the agent is done with a message, and when the person comes back to the app.
  const load = useCallback((): Promise<FileRead | void> => (picture ? Promise.resolve() : code.file(id, path).then((f) => { setFile(f); setProblem(null); return f; }, (e) => setProblem(says(e, "This file could not be read.")))), [id, path, picture]);
  useEffect(() => { void load(); }, [load, busy, thread.changed]);
  useEffect(() => {
    const back = () => { if (!document.hidden) void load(); };
    document.addEventListener("visibilitychange", back);
    window.addEventListener("focus", back);
    return () => { document.removeEventListener("visibilitychange", back); window.removeEventListener("focus", back); };
  }, [load]);
  useEffect(() => { if (open.line) setAsPage(false); }, [open.line]);
  // Saved as it is typed, one write per pause.
  useEffect(() => {
    const timer = window.setTimeout(() => edits.put(cwd, path, edit), 250);
    return () => window.clearTimeout(timer);
  }, [edit, cwd, path]);
  const last = useRef(edit);
  last.current = edit;
  useEffect(() => () => edits.put(cwd, path, last.current), [cwd, path]);

  const editor = useEditor();
  const outside = editor && !picture ? `Open in ${editor}` : "Open in its own program";
  const text = edit?.text ?? file?.text ?? "";
  const other = Boolean(edit && file?.text != null && file.mark !== edit.was);
  const type = (next: string) => file && setEdit(next === file.text ? null : { text: next, was: edit?.was ?? file.mark });
  const save = async (was = edit?.was) => {
    if (!edit || saving || was === undefined) return;
    setSaving(true);
    try {
      const mark = await code.saveFile(id, path, edit.text, was);
      setFile((f) => f && { ...f, text: edit.text, mark });
      setEdit((since) => (since && since.text !== edit.text ? { text: since.text, was: mark } : null));
    } catch (e) {
      // Somebody else changed it: the two buttons below say so, and a notice would lie over them.
      const now = await load();
      if (!now || now.mark === was) complain(e, "The file could not be saved.");
    }
    setSaving(false);
  };
  const note = (words: string) => {
    if (noting && words.trim()) setNotes(id, [...notesOf(id), { id: crypto.randomUUID(), path, from: noting.from, to: noting.to, old: false, code: text.split("\n").slice(noting.from - 1, noting.to).join("\n"), text: words.trim() }]);
    setNoting(null);
  };
  const lines = marked && (marked.to > marked.from ? `lines ${marked.from} to ${marked.to}` : `line ${marked.from}`);
  return (
    <section className="tm-code-file-view" aria-label={path} data-testid="code-file" onKeyDown={(e) => { if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === "f" && file?.text != null && !asPage) { e.preventDefault(); e.stopPropagation(); setFinding(true); } }}>
      <header className="tm-page-head tm-code-side-head">
        <button type="button" className="tm-icon-btn" aria-label="All files" data-tip="All files" onClick={onBack}><ArrowLeft size={16} aria-hidden /></button>
        <h3 title={path}>{fileName(path)}<small className="tm-mono">{path.split("/").slice(0, -1).join("/")}</small></h3>
        {reads && <button type="button" className="tm-icon-btn" aria-label="Read as a page" data-tip="Read as a page" aria-pressed={asPage} onClick={() => setAsPage(!asPage)}><BookOpen size={15} aria-hidden /></button>}
        <Copy text={path} what="the path" />
        <button type="button" className="tm-icon-btn" aria-label={outside} data-tip={outside} onClick={() => (editor && !picture ? openInEditor(`${cwd}/${path}`, marked?.from ?? (typeof open.line === "number" ? open.line : open.line?.n)) : openLinkedFile(`${cwd}/${path}`))}><ExternalLink size={14} aria-hidden /></button>
        <button type="button" className="tm-icon-btn" aria-label="Close" onClick={onClose}><X size={16} aria-hidden /></button>
      </header>
      {problem && <p className="tm-code-quiet" role="alert">{problem}</p>}
      {picture ? <Picture id={id} path={path} /> : file && (file.text == null ? <p className="tm-code-quiet">{file.why}</p> : (
        <>
          {finding && <FindBar column={scroller} scroller={scroller} blocks=".tm-src-chunk" down turns={text} onLeave={NOTHING} onClose={() => setFinding(false)} />}
          {asPage ? <div className="tm-code-paper"><NextMarkdown text={text} /></div>
            : <Editor path={path} text={text} line={open.line} onChange={type} onSave={() => void save()} onMarked={setMarked} scroller={scroller} />}
          {noting && <div className="tm-code-filenote"><Writing lines={noting.to - noting.from + 1} onDone={note} /></div>}
          {(edit || (lines && !noting)) && (
            <footer className="tm-code-file-foot">
              {other ? <>
                <p>This file was changed since you began to type.</p>
                <button type="button" className="tm-btn-subtle" onClick={() => setEdit(null)}>Take the new one</button>
                <button type="button" className="tm-btn-accent" onClick={() => void save(file.mark)}>Keep mine</button>
              </> : <>
                {lines && !noting && <button type="button" className="tm-btn-subtle" onPointerDown={(e) => e.preventDefault()} onClick={() => setNoting(marked)}><MessageSquarePlus size={14} aria-hidden /> Write about {lines}</button>}
                <span className="tm-code-gap" />
                {edit && <><button type="button" className="tm-btn-subtle" onClick={() => setEdit(null)}>Undo all</button><button type="button" className="tm-btn-accent" disabled={saving} data-tip="Save" data-keys={`${MOD} S`} onClick={() => void save()}>{saving ? "Saving…" : "Save"}</button></>}
              </>}
            </footer>
          )}
        </>
      ))}
    </section>
  );
}
const NOTHING = () => undefined;

function Picture({ id, path }: { id: string; path: string }) {
  const [url, setUrl] = useState<string | null>(null);
  const [size, setSize] = useState("");
  const [gone, setGone] = useState(false);
  useEffect(() => {
    let live = true;
    let made: string | null = null;
    const bearer = token();
    void fetch(`${server()}/api/code/threads/${encodeURIComponent(id)}/picture?path=${encodeURIComponent(path)}`, { headers: bearer ? { authorization: `Bearer ${bearer}` } : {} })
      .then(async (r) => { if (!r.ok) throw new Error(); const blob = await r.blob(); if (live) setUrl((made = URL.createObjectURL(blob))); }).catch(() => live && setGone(true));
    return () => { live = false; if (made) URL.revokeObjectURL(made); };
  }, [id, path]);
  if (gone) return <p className="tm-code-quiet">This picture could not be shown.</p>;
  return <div className="tm-code-picture">{url && <img src={url} alt={path} onLoad={(e) => setSize(`${e.currentTarget.naturalWidth} × ${e.currentTarget.naturalHeight}`)} />}<p className="tm-tabular">{size}</p></div>;
}


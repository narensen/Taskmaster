import { lazy, Suspense, useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState, type ClipboardEvent, type KeyboardEvent, type ReactNode, type Ref } from "react";
import { ArrowUp, FileCode2, FileText, GitBranch, Folder, Paperclip, Square, X } from "lucide-react";
import type { Provider } from "../../api";
import { providerName } from "../../providers/logos";
import { store } from "../store/clientStore";
import { go } from "../store/router";
import { Select, type Choice as Option } from "../ui/Select";
import { filesAreHere } from "../ui/filesHere";
import { canAsk, code, takesEffort, type Mode, type Place, type Said } from "./codeApi";
import { isPicture, Pictures } from "./pictures";
import { fileName } from "./TurnView";

const FilePicker = lazy(() => import("../ui/FilePicker").then((m) => ({ default: m.FilePicker })));
const MAX = 12 * 1024 * 1024;
const DRAFT = "taskmaster.code.draft.v1:";

export interface Setting { engine: string; model: string | null; effort: string | null; mode: Mode }

const MODES: Record<Mode, { label: string; says: string }> = {
  plan: { label: "Plan", says: "Reads and answers. Changes nothing." },
  ask: { label: "Ask first", says: "Edits files, and asks before it runs a command." },
  free: { label: "Work freely", says: "Edits and runs commands inside a sandbox." },
  full: { label: "Full access", says: "No sandbox: it can do whatever you can do in a terminal." },
};

const FILES = ":files";
const readDraft = (key: string) => {
  try { return localStorage.getItem(DRAFT + key) ?? ""; } catch { return ""; }
};
const keepDraft = (key: string, text: string) => {
  try { if (text) localStorage.setItem(DRAFT + key, text); else localStorage.removeItem(DRAFT + key); } catch { /* A private window forgets. */ }
};
const attachedAs = (path: string): Attached => ({ key: crypto.randomUUID(), name: fileName(path), path });
const readFiles = (key: string): Attached[] => {
  try { return (JSON.parse(readDraft(key + FILES) || "[]") as string[]).map(attachedAs); } catch { return []; }
};
const keepFiles = (key: string, files: Attached[]) => {
  const paths = files.flatMap((f) => (f.path ? [f.path] : []));
  keepDraft(key + FILES, paths.length ? JSON.stringify(paths) : "");
};

/** More than this is a log or a file. It goes along as one, and the box stays readable. */
const LONG = { letters: 4000, lines: 60 };
/** What keys look like. The agent, and the company behind it, would read them. */
const SECRET = /\b(?:sk-[\w-]{20,}|gh[pousr]_\w{30,}|github_pat_\w{30,}|glpat-[\w-]{18,}|xox[abprs]-[\w-]{10,}|npm_\w{30,}|AKIA[0-9A-Z]{16}|AIza[\w-]{30,}|(?:sk|rk)_live_\w{16,})|-----BEGIN [A-Z ]*PRIVATE KEY-----(?:[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----)?/;

/** The word being typed at the caret, when it starts with `@`. */
export function mentionAt(text: string, caret: number): { from: number; q: string } | null {
  const m = /(?:^|\s)@([^\s@]*)$/.exec(text.slice(0, caret));
  return m ? { from: caret - m[1]!.length - 1, q: m[1]! } : null;
}

export interface Writer { add: (text: string, files?: string[]) => void; focus: () => void; pickEngine: () => void }
interface Attached { key: string; name: string; path?: string; bad?: string; /** Of a picture that came from here. */ url?: string; /** Of a long paste, to put it into the box after all. */ words?: string }

const read = (file: File) => new Promise<string>((done, failed) => {
  const reader = new FileReader();
  reader.onload = () => done(String(reader.result).split(",")[1] ?? "");
  reader.onerror = () => failed(new Error("The file could not be read."));
  reader.readAsDataURL(file);
});

/** The box a message is written in, for a new thread and for one that exists. */
export function Compose({ draftKey, root, engines, looking, setting, onSetting, place, onPlace, busy, asking, placeholder, onSend, onStop, onText, said, notes = 0, onEdit, above, ref, inputRef }: {
  draftKey: string;
  /** Where `@` looks for files. */
  root: string | null;
  engines: Provider[];
  /** The list of engines is not there yet. */
  looking?: boolean;
  setting: Setting;
  onSetting: (next: Partial<Setting>) => void;
  /** Only for a new thread: in the project, or on a branch of its own. */
  place?: "here" | "branch" | null;
  onPlace?: (place: "here" | "branch") => void;
  busy: boolean;
  asking?: boolean;
  placeholder: string;
  /** Resolves to false when it did not go. Then the words come back. */
  onSend: (said: Said, now: boolean) => Promise<boolean>;
  onStop?: () => void;
  onText?: (text: string) => void;
  /** What was said here before, the newest first. */
  said?: string[];
  /** Notes that go along, so that there is something to send without a word. */
  notes?: number;
  /** Take the last waiting message back into the box. */
  onEdit?: () => void;
  above?: ReactNode;
  ref?: Ref<Writer>;
  inputRef: React.RefObject<HTMLTextAreaElement | null>;
}) {
  const [text, setText] = useState(() => readDraft(draftKey));
  const [files, setFiles] = useState<Attached[]>(() => readFiles(draftKey));
  const [sending, setSending] = useState(false);
  const [picking, setPicking] = useState(false);
  const [found, setFound] = useState<Place[]>([]);
  const [at, setAt] = useState<{ from: number; q: string } | null>(null);
  const [active, setActive] = useState(0);
  const chooser = useRef<HTMLInputElement>(null);
  const bar = useRef<HTMLDivElement>(null);
  const key = useRef(draftKey);
  const now = useRef(text);
  now.current = text;
  const held = useRef(files);
  held.current = files;
  const past = useRef(-1);
  const plain = useRef(false);

  useEffect(() => {
    if (key.current === draftKey) return;
    keepDraft(key.current, now.current);
    keepFiles(key.current, held.current);
    key.current = draftKey;
    past.current = -1;
    setText(readDraft(draftKey));
    setFiles(readFiles(draftKey));
    setAt(null);
  }, [draftKey]);
  useEffect(() => {
    onText?.(text);
    const timer = window.setTimeout(() => keepDraft(key.current, text), 300);
    return () => window.clearTimeout(timer);
  }, [text, onText]);
  useEffect(() => keepFiles(key.current, files), [files]);
  useEffect(() => () => keepDraft(key.current, now.current), []);

  // One question per pause in typing, and only while a word with @ is being typed.
  useEffect(() => {
    if (!at || !root) return setFound([]);
    let live = true;
    const timer = window.setTimeout(() => code.mention(root, at.q).then((all) => { if (live) { setFound(all); setActive(0); } }, () => live && setFound([])), 70);
    return () => { live = false; window.clearTimeout(timer); };
  }, [at, root]);

  const add = useCallback((more: string, paths?: string[]) => {
    if (paths?.length) setFiles((was) => [...was, ...paths.map(attachedAs)]);
    setText((was) => (was && !/\s$/.test(was) ? `${was} ${more}` : was + more));
    requestAnimationFrame(() => { const el = inputRef.current; el?.focus(); el?.setSelectionRange(el.value.length, el.value.length); });
  }, [inputRef]);
  useImperativeHandle(ref, () => ({ add, focus: () => inputRef.current?.focus(), pickEngine: () => bar.current?.querySelector<HTMLButtonElement>("[data-testid=code-engine]")?.click() }), [add, inputRef]);

  const mention = (hit: Place) => {
    if (!at) return;
    const el = inputRef.current;
    const caret = el?.selectionStart ?? text.length;
    const put = `${hit.path}${hit.names[0] && !hit.path.toLowerCase().includes(at.q.toLowerCase()) ? `:${hit.names[0][1]}` : ""} `;
    setText(text.slice(0, at.from) + put + text.slice(caret));
    setAt(null);
    const end = at.from + put.length;
    requestAnimationFrame(() => { el?.focus(); el?.setSelectionRange(end, end); });
  };

  const take = (list: FileList | File[] | null, words?: string) => {
    for (const file of list ?? []) {
      const id = crypto.randomUUID();
      const bad = file.size > MAX ? "Over the 12 MB limit" : undefined;
      setFiles((was) => [...was, { key: id, name: file.name, bad, words, url: !bad && isPicture(file.name) ? URL.createObjectURL(file) : undefined }]);
      if (bad) continue;
      const put = (part: Partial<Attached>) => setFiles((was) => was.map((f) => (f.key === id ? { ...f, ...part } : f)));
      read(file).then((data) => code.attach(file.name, data)).then((path) => put({ path }), () => put({ bad: "Did not arrive" }));
    }
  };

  const waits = files.some((f) => !f.path && !f.bad);
  // A new thread starts once. In one that exists, the next message may follow while the last is still on its way.
  const line = useRef(Promise.resolve(true));
  const can = Boolean(setting.engine) && !(sending && place !== undefined) && !waits && (text.trim().length > 0 || notes > 0 || files.some((f) => f.path));
  const send = async (first = false) => {
    if (!can) return;
    const said = { text: text.trim(), files: files.flatMap((f) => (f.path ? [f.path] : [])) };
    const were = files;
    const from = key.current;
    setSending(true);
    setText("");
    setFiles([]);
    keepDraft(from, "");
    line.current = line.current.then(() => onSend(said, first));
    if (!(await line.current)) {
      if (key.current === from) {
        setText((since) => (since.trim() ? `${said.text}\n${since}` : said.text));
        setFiles((since) => [...were, ...since]);
      } else keepDraft(from, said.text);
    }
    setSending(false);
  };

  const drop = (gone: Attached) => {
    if (gone.url) URL.revokeObjectURL(gone.url);
    setFiles((was) => was.filter((f) => f.key !== gone.key));
  };
  /** A long paste goes along as a file, unless Shift was held. */
  const paste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
    const asText = plain.current;
    plain.current = false;
    if (e.clipboardData.files.length) { e.preventDefault(); return take(e.clipboardData.files); }
    const words = e.clipboardData.getData("text/plain");
    if (asText || (words.length < LONG.letters && words.split("\n", LONG.lines + 1).length <= LONG.lines)) return;
    e.preventDefault();
    const nr = files.filter((f) => f.name.startsWith("pasted")).length;
    take([new File([words], `pasted${nr ? `-${nr + 1}` : ""}.txt`, { type: "text/plain" })], words);
  };
  const remember = (e: KeyboardEvent<HTMLTextAreaElement>): boolean => {
    if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return false;
    const up = e.key === "ArrowUp";
    const shown = past.current >= 0 && text === said?.[past.current];
    if (!shown) past.current = -1;
    if (up && !text && onEdit) { onEdit(); return true; }
    if (!said?.length || !(shown || (up && !text))) return false;
    const to = past.current + (up ? 1 : -1);
    if (to >= said.length) return true;
    past.current = to;
    setText(to < 0 ? "" : said[to]!);
    return true;
  };

  const keys = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.nativeEvent.isComposing) return;
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "v") plain.current = e.shiftKey;
    if (at && found.length) {
      const to = { ArrowDown: active + 1, ArrowUp: active - 1 }[e.key];
      if (to !== undefined) { e.preventDefault(); return setActive((to + found.length) % found.length); }
      if (e.key === "Enter" || e.key === "Tab") { e.preventDefault(); return mention(found[active]!); }
      if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); return setAt(null); }
    }
    if (!e.shiftKey && !e.altKey && !e.ctrlKey && !e.metaKey && remember(e)) return e.preventDefault();
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void send(busy && (e.ctrlKey || e.metaKey));
    }
  };

  const shots = files.flatMap((f) => (!f.bad && isPicture(f.name) && (f.url || f.path) ? [{ key: f.key, name: f.name, path: f.path, url: f.url }] : []));
  const secret = SECRET.test(text);
  const why = can ? undefined : waits ? "A file is still on its way" : !setting.engine ? "Choose an engine first" : sending ? "On its way" : "Write something first";

  const options = useMemo<Option[]>(() => {
    const all: Option[] = [];
    for (const p of engines) {
      const usual = p.models.find((m) => m.default);
      all.push({ value: `${p.id}|`, label: providerName(p.id, p.name), note: usual ? usual.name : "Its own choice" });
      for (const m of p.models) if (!m.default) all.push({ value: `${p.id}|${m.id}`, label: m.name, note: providerName(p.id, p.name) });
    }
    const mine = `${setting.engine}|${setting.model ?? ""}`;
    if (setting.engine && !all.some((o) => o.value === mine)) all.unshift({ value: mine, label: setting.model ?? providerName(setting.engine), note: providerName(setting.engine) });
    return all;
  }, [engines, setting.engine, setting.model]);

  const choose = (value: string) => {
    const cut = value.indexOf("|");
    const engine = value.slice(0, cut);
    const mode = setting.mode === "ask" && !canAsk(engine) ? "plan" : setting.mode;
    if (mode !== setting.mode) store.pushNotice(`${providerName(engine)} cannot stop to ask, so it only plans now. Choose how it may work beside its name.`);
    onSetting({ engine, model: value.slice(cut + 1) || null, mode, ...(takesEffort(engine) ? {} : { effort: null }) });
  };

  return (
    <form className="tm-code-compose" onSubmit={(e) => { e.preventDefault(); void send(); }}
      onDragOver={(e) => { if (e.dataTransfer.types.includes("Files")) e.preventDefault(); }}
      onDrop={(e) => { if (e.dataTransfer.files.length) { e.preventDefault(); take(e.dataTransfer.files); } }}
      data-testid="code-composer">
      {above}
      <div className="tm-composer-box">
        {at && found.length > 0 && (
          <div className="tm-code-mention" role="listbox" aria-label="Files and names" id="code-mention">
            {found.map((hit, i) => (
              <div key={hit.path} id={`code-mention-${i}`} role="option" aria-selected={i === active} className={i === active ? "is-active" : ""} onPointerMove={() => i !== active && setActive(i)} onPointerDown={(e) => { e.preventDefault(); mention(hit); }}>
                {hit.names.length ? <FileCode2 size={14} aria-hidden /> : <FileText size={14} aria-hidden />}
                <span>{fileName(hit.path)}</span>
                <small className="tm-mono">{hit.names.length ? hit.names.slice(0, 2).map(([name]) => name).join(", ") : hit.path.split("/").slice(0, -1).join("/")}</small>
              </div>
            ))}
          </div>
        )}
        {files.length > 0 && (
          <div className="tm-code-attached">
            <Pictures shots={shots} foot={(s) => <button type="button" className="tm-code-shot-x" aria-label={`Take ${s.name} away`} onClick={() => drop(files.find((f) => f.key === s.key)!)}><X size={11} strokeWidth={2.4} aria-hidden /></button>} />
            {files.filter((f) => !shots.some((s) => s.key === f.key)).map((f) => (
              <span key={f.key} data-bad={f.bad ? "" : undefined} data-waits={!f.path && !f.bad ? "" : undefined}>
                <FileText size={13} aria-hidden /> {f.name}{f.bad && <em> {f.bad}</em>}
                {f.words && <button type="button" className="is-word" data-tip="Put the words into the box" onClick={() => { drop(f); add(f.words!); }}>As text</button>}
                <button type="button" aria-label={`Take ${f.name} away`} onClick={() => drop(f)}><X size={12} aria-hidden /></button>
              </span>
            ))}
          </div>
        )}
        <div className="tm-composer-grow" data-replicated-value={text.endsWith("\n") ? `${text} ` : text}>
          <textarea ref={inputRef} rows={1} value={text} placeholder={placeholder} aria-label={placeholder} aria-controls={at && found.length ? "code-mention" : undefined} aria-activedescendant={at && found.length ? `code-mention-${active}` : undefined}
            onChange={(e) => { setText(e.target.value); setAt(mentionAt(e.target.value, e.target.selectionStart)); }}
            onSelect={(e) => { if (at) setAt(mentionAt(e.currentTarget.value, e.currentTarget.selectionStart)); }}
            onBlur={() => setAt(null)} onKeyDown={keys}
            onPaste={paste}
            data-testid="code-input" />
        </div>
        <input ref={chooser} type="file" multiple hidden onChange={(e) => { take([...(e.target.files ?? [])]); e.target.value = ""; }} />
        <div className="tm-code-bar" ref={bar}>
          <button type="button" className="tm-icon-btn" aria-label="Attach files" data-tip="Attach files" onClick={() => (filesAreHere() ? setPicking(true) : chooser.current?.click())}><Paperclip size={16} strokeWidth={1.7} aria-hidden /></button>
          {!setting.engine ? <span className="tm-code-seek">{looking ? "Finding your engines…" : <>No engine is installed. <a href="/settings/engines" onClick={(e) => { e.preventDefault(); go("/settings/engines"); }}>Get one</a></>}</span> : <Select className="tm-code-pick" aria-label="Engine and model" value={`${setting.engine}|${setting.model ?? ""}`} options={options} onChange={choose} data-testid="code-engine" />}
          {takesEffort(setting.engine) && <Select className="tm-code-pick" aria-label="Effort" value={setting.effort ?? ""} options={[{ value: "", label: "Usual effort" }, { value: "low", label: "Low effort" }, { value: "medium", label: "Medium effort" }, { value: "high", label: "High effort" }]} onChange={(v) => onSetting({ effort: v || null })} />}
          <Select className="tm-code-pick" aria-label="What it may do" value={setting.mode} options={(Object.keys(MODES) as Mode[]).filter((m) => m !== "ask" || canAsk(setting.engine)).map((m) => ({ value: m, label: MODES[m].label, note: MODES[m].says }))} onChange={(v) => onSetting({ mode: v as Mode })} data-testid="code-mode" />
          {place && onPlace && (
            <button type="button" className="tm-code-place" aria-pressed={place === "branch"} data-tip={place === "branch" ? "On a branch and in a folder of its own" : "In the project itself, beside you"} onClick={() => onPlace(place === "branch" ? "here" : "branch")} data-testid="code-place">
              {place === "branch" ? <GitBranch size={14} aria-hidden /> : <Folder size={14} aria-hidden />}{place === "branch" ? "Own branch" : "In the project"}
            </button>
          )}
          <span className="tm-code-gap" />
          {busy && onStop && <button type="button" className="tm-btn-subtle" onClick={onStop} data-testid="code-stop"><Square size={12} strokeWidth={2} aria-hidden /> Stop</button>}
          {busy && !asking && can && <button type="button" className="tm-btn-subtle" onClick={() => void send(true)} data-tip="Stop what it does and read this first" data-keys="Ctrl Enter" data-testid="code-now">Send now</button>}
          <span className="tm-code-send" data-tip={why}><button type="submit" className="tm-btn-accent tm-send-btn" disabled={!can} data-testid="code-send"><ArrowUp size={15} strokeWidth={2} aria-hidden /> {busy ? "Queue" : "Send"}</button></span>
        </div>
      </div>
      {secret && <p className="tm-code-warn" role="status" data-testid="code-secret">That looks like a key. {providerName(setting.engine)} would read it. <button type="button" className="tm-btn-text" onClick={() => setText((was) => was.replace(new RegExp(SECRET.source, "g"), "").trimEnd())}>Take it out</button></p>}
      {setting.mode === "full" && <p className="tm-code-warn">{MODES.full.says}</p>}
      {picking && (
        <Suspense fallback={null}>
          <FilePicker title="Attach files" action="Attach" multiple onClose={() => { setPicking(false); requestAnimationFrame(() => inputRef.current?.focus()); }}
            // They are on this computer already, so the agent reads them where they are.
            onPick={(all) => { setPicking(false); setFiles((was) => [...was, ...all.map((f) => ({ key: crypto.randomUUID(), name: f.name, path: f.path }))]); requestAnimationFrame(() => inputRef.current?.focus()); }}
            onSystem={() => { setPicking(false); chooser.current?.click(); }} />
        </Suspense>
      )}
    </form>
  );
}


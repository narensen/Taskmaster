import { Check, RotateCw, X } from "lucide-react";
import { memo, useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { api, type BrowseEntry, type DocArtifact } from "../../api";
import { store } from "../store/clientStore";
import { extOf, kindOf, mayHavePicture, sizeText } from "../ui/files";
import { filesAreHere } from "../ui/filesHere";
import "./files.css";

export const MAX_FILE_BYTES = 25 * 1024 * 1024;
/** A file on this computer is there in a blink. It takes this long to be seen arriving; sending never waits for it. */
const SEEN_MS = 650;

interface Going {
  key: string;
  name: string;
  size: number;
  picture?: string;
  /** How much of it is there, from 0 to 1. Unset while nobody can tell. */
  part?: number;
  /** Taskmaster's name for it, once it is there. */
  id?: string;
  problem?: string;
  /** On its way inside a message, so it is drawn there and not here. */
  gone?: boolean;
  /** It can never go, so it is not offered again. */
  never?: boolean;
}

interface Kept { name: string; size: number; picture?: string; at: number }
const MAX_KEPT = 60;
const MAX_PICTURES = 80;
/** What a file looked like here, so a message shows it at once. Sixty at most, the oldest goes first. */
const kept = new Map<string, Kept>();
const pictures = new Map<string, Promise<string | undefined>>();
const pictureUrls = new Map<string, string>();

function isPictureStillReferenced(url: string): boolean {
  for (const k of kept.values()) {
    if (k.picture === url) return true;
  }
  for (const u of pictureUrls.values()) {
    if (u === url) return true;
  }
  return false;
}

function keep(id: string, file: Kept) {
  if (kept.has(id)) kept.delete(id);
  kept.set(id, file);
  if (kept.size <= MAX_KEPT) return;
  const [oldest, was] = kept.entries().next().value!;
  kept.delete(oldest);
  if (was.picture && !isPictureStillReferenced(was.picture)) URL.revokeObjectURL(was.picture);
}

/** The small picture of a file on Taskmaster's computer. Asked for once, LRU-capped. */
function pictureAt(path: string): Promise<string | undefined> {
  let had = pictures.get(path);
  if (had) {
    pictures.delete(path);
    pictures.set(path, had);
    return had;
  }
  had = api
    .browseThumb(path)
    .then((blob) => {
      if (!blob) return undefined;
      const url = URL.createObjectURL(blob);
      if (pictures.get(path) === had) {
        pictureUrls.set(path, url);
      } else if (!isPictureStillReferenced(url)) {
        URL.revokeObjectURL(url);
      }
      return url;
    })
    .catch(() => undefined);
  pictures.set(path, had);
  if (pictures.size > MAX_PICTURES) {
    const oldestPath = pictures.keys().next().value;
    if (oldestPath !== undefined) {
      pictures.delete(oldestPath);
      const evictedUrl = pictureUrls.get(oldestPath);
      pictureUrls.delete(oldestPath);
      if (evictedUrl && !isPictureStillReferenced(evictedUrl)) {
        URL.revokeObjectURL(evictedUrl);
      }
    }
  }
  return had;
}

async function smallPicture(file: File): Promise<string | undefined> {
  if (!file.type.startsWith("image/")) return undefined;
  try {
    const whole = await createImageBitmap(file);
    const k = Math.min(1, 160 / Math.min(whole.width, whole.height));
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(whole.width * k));
    canvas.height = Math.max(1, Math.round(whole.height * k));
    canvas.getContext("2d")!.drawImage(whole, 0, 0, canvas.width, canvas.height);
    whole.close();
    const blob = await new Promise<Blob | null>((done) => canvas.toBlob(done, "image/webp", 0.85));
    return blob ? URL.createObjectURL(blob) : undefined;
  } catch {
    return undefined;
  }
}

const asBase64 = (file: File) => new Promise<string>((resolve, reject) => {
  const reader = new FileReader();
  reader.onload = () => resolve(String(reader.result ?? "").replace(/^[^,]*,/, ""));
  reader.onerror = () => reject(new Error("This file could not be read."));
  reader.readAsDataURL(file);
});

let count = 0;

/** The files beside the message box. They go one after the other, and the person can go on typing. */
export function useFiles() {
  const [files, setFiles] = useState<Going[]>([]);
  const jobs = useRef(new Map<string, { run: () => Promise<string | undefined>; done: Promise<string | undefined> }>());
  const going = useRef<string[]>([]);
  const line = useRef<Promise<unknown>>(Promise.resolve());
  // One file at a time, a few changes a second, drawn in this row only.
  const change = useCallback((key: string, next: Partial<Going>) => setFiles((now) => now.map((f) => (f.key === key ? { ...f, ...next } : f))), []);

  const start = useCallback((key: string, run: () => Promise<string | undefined>) => {
    const done = line.current.then(() => (jobs.current.has(key) ? run() : undefined));
    line.current = done;
    jobs.current.set(key, { run, done });
  }, []);

  const queue = useCallback((name: string, size: number, get: (key: string) => Promise<DocArtifact>, look: () => Promise<string | undefined>) => {
    const key = `f${++count}`;
    const never = size > MAX_FILE_BYTES;
    setFiles((now) => [...now, { key, name, size, never, problem: never ? "Over the 25 MB limit" : undefined }]);
    if (never) return;
    const picture = look();
    void picture.then((url) => url && change(key, { picture: url }));
    start(key, async () => {
      const began = performance.now();
      try {
        const doc = await get(key);
        change(key, { part: 1 });
        keep(doc.id, { name, size: doc.size_bytes || size, picture: await Promise.race([picture, undefined]), at: Date.now() });
        void picture.then((url) => { const k = kept.get(doc.id); if (k && url) k.picture = url; });
        setTimeout(() => change(key, { id: doc.id }), Math.max(0, SEEN_MS - (performance.now() - began)));
        return doc.id;
      } catch (e) {
        change(key, { part: undefined, problem: e instanceof Error ? e.message : "The file did not reach Taskmaster. Try again." });
        return undefined;
      }
    });
  }, [change, start]);

  const addFiles = useCallback((list: FileList | null) => {
    if (!list) return;
    for (let i = 0; i < list.length; i += 1) {
      const file = list[i];
      if (!file) continue;
      queue(file.name || "Pasted file", file.size, async (key) => {
        change(key, { part: 0 });
        return api.uploadComputerFile({ name: file.name || "pasted", data_base64: await asBase64(file) }, (part) => change(key, { part }));
      }, () => smallPicture(file));
    }
  }, [queue, change]);

  const addPicked = useCallback((list: BrowseEntry[]) => {
    for (const file of list) {
      queue(file.name, file.size, () => api.pickComputerFile(file.path), async () => (mayHavePicture(file.name) ? pictureAt(file.path) : undefined));
    }
  }, [queue]);

  const retryFile = useCallback((key: string) => {
    const job = jobs.current.get(key);
    if (!job) return;
    change(key, { problem: undefined, part: undefined });
    start(key, job.run);
  }, [change, start]);

  /** The person took it out. */
  const dropFile = useCallback((which: string) => {
    jobs.current.delete(which);
    setFiles((now) => now.filter((f) => f.key !== which));
  }, []);

  /** Their names once all of them are there. Null when one could not go: the person decides about it. */
  const landed = useCallback(async (): Promise<string[] | null> => {
    const all = [...jobs.current.entries()];
    const ids = await Promise.all(all.map(([, job]) => job.done));
    if (ids.some((id) => !id) || files.some((f) => f.never)) {
      store.pushNotice("Not sent yet. Remove the file that could not be added, or try it again.", "error");
      return null;
    }
    going.current = all.map(([key]) => key);
    setFiles((now) => now.map((f) => (going.current.includes(f.key) ? { ...f, gone: true } : f)));
    return ids as string[];
  }, [files]);

  /** The message went, or it did not and its files stand beside the box again. */
  const settle = useCallback((went: boolean) => {
    const keys = going.current;
    going.current = [];
    if (went) keys.forEach((key) => jobs.current.delete(key));
    setFiles((now) => (went ? now.filter((f) => !keys.includes(f.key)) : now.map((f) => (keys.includes(f.key) ? { ...f, gone: false } : f))));
  }, []);

  return { files, addFiles, addPicked, retryFile, dropFile, landed, settle };
}

/** A sheet of paper, or the picture itself. */
function Sheet({ name, picture }: { name: string; picture?: string }) {
  return picture ? <img src={picture} alt="" draggable={false} /> : <span className="tm-file-sheet"><b>{extOf(name).slice(0, 4).toUpperCase() || "FILE"}</b></span>;
}

function FileCard({ file, waiting, onRetry, onDrop }: { file: Going; waiting: boolean; onRetry: (key: string) => void; onDrop: (key: string) => void }) {
  const state = file.problem ? "failed" : file.id ? "there" : "going";
  const percent = file.part === undefined ? undefined : Math.round(file.part * 100);
  const line = file.problem ?? (state === "there" ? sizeText(file.size) : percent && percent < 100 ? `Adding, ${percent}%` : "Adding…");
  return (
    <li className="tm-file" data-state={state} data-kind={kindOf(file.name)} style={{ "--part": file.part ?? 0 } as CSSProperties} data-testid="attached-file">
      <span
        className="tm-file-face"
        {...(state === "going" && { role: "progressbar", "aria-label": `Adding ${file.name}`, "aria-valuemin": 0, "aria-valuemax": 100, "aria-valuenow": percent })}
      >
        <span className="tm-file-ghost"><Sheet name={file.name} picture={file.picture} /></span>
        {/* The file rises out of its own outline, as much of it as is there. Two moves that cancel out, so nothing is painted again. */}
        <span className="tm-file-rise"><span><Sheet name={file.name} picture={file.picture} /></span></span>
        <span className="tm-file-edge" aria-hidden><i /></span>
        <span className="tm-file-tick" aria-hidden><Check size={11} strokeWidth={3.4} /></span>
      </span>
      <span className="tm-file-words">
        <span className="tm-file-name" data-tip={file.name}>{file.name}</span>
        <span className="tm-file-line" role={file.problem ? "alert" : undefined}>{line}</span>
      </span>
      {file.problem && !file.never && (
        <button type="button" className="tm-file-btn" aria-label={`Add ${file.name} again`} data-tip="Try again" onClick={() => onRetry(file.key)}><RotateCw size={14} aria-hidden /></button>
      )}
      <button type="button" className="tm-file-btn" aria-label={`Remove ${file.name}`} disabled={waiting} onClick={() => onDrop(file.key)}><X size={14} aria-hidden /></button>
    </li>
  );
}

export function FileCards({ files, waiting, onRetry, onDrop }: { files: Going[]; waiting: boolean; onRetry: (key: string) => void; onDrop: (key: string) => void }) {
  const here = files.filter((f) => !f.gone);
  if (!here.length) return null;
  return <ul className="tm-files" aria-label="Files for this message">{here.map((f) => <FileCard key={f.key} file={f} waiting={waiting} onRetry={onRetry} onDrop={onDrop} />)}</ul>;
}

const SentFile = memo(function SentFile({ id, name, size, path, url }: { id: string; name: string; size: number; path?: string; url?: string }) {
  const [picture, setPicture] = useState(() => kept.get(id)?.picture);
  // It flew up from the message box a moment ago. An old one just stands there.
  const [fresh] = useState(() => Date.now() - (kept.get(id)?.at ?? 0) < 60_000);
  useEffect(() => {
    if (picture || !path || !mayHavePicture(name)) return;
    let gone = false;
    void pictureAt(path).then((url) => { if (url && !gone) setPicture(url); });
    return () => { gone = true; };
  }, [picture, path, name]);
  const here = filesAreHere();
  const open = () => {
    if (!here) return void (url && window.open(api.computerDocAssetUrl(url), "_blank", "noopener"));
    void api.openComputerDoc(id).catch((e) => store.pushNotice(e instanceof Error ? e.message : "This file could not be opened.", "error"));
  };
  return (
    <li>
      <button type="button" className="tm-file is-sent" data-state="there" data-kind={kindOf(name)} data-fresh={fresh || undefined} data-tip="Open" disabled={!here && !url} onClick={open}>
        <span className="tm-file-face"><Sheet name={name} picture={picture} /></span>
        <span className="tm-file-words">
          <span className="tm-file-name">{name}</span>
          {size > 0 && <span className="tm-file-line">{sizeText(size)}</span>}
        </span>
      </button>
    </li>
  );
});

/** The files in a message. While it is still on its way only their names here are known. */
export function SentFiles({ files, ids }: { files?: DocArtifact[]; ids?: string[] }) {
  const all = files?.map((f) => ({ id: f.id, name: f.filename, size: f.size_bytes, path: f.path, url: f.download_url }))
    ?? (ids ?? []).flatMap((id) => { const k = kept.get(id); return k ? [{ id, name: k.name, size: k.size, path: undefined, url: undefined }] : []; });
  if (!all.length) return null;
  return <ul className="tm-files is-sent">{all.map((f) => <SentFile key={f.id} {...f} />)}</ul>;
}

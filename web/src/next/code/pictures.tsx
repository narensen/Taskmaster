import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, X } from "lucide-react";
import { api, server, token } from "../../api";
import { Grow } from "../motion/move";

const MAX_KEPT = 60;
const kept = new Map<string, Promise<string | null>>();

export const isPicture = (name: string) => /\.(png|jpe?g|gif|webp|avif|bmp)$/i.test(name);

async function fetched(path: string): Promise<string | null> {
  const bearer = token();
  const headers: HeadersInit = bearer ? { authorization: `Bearer ${bearer}` } : {};
  const r = await fetch(`${server()}/api/code/attached?path=${encodeURIComponent(path)}`, { headers }).catch(() => null);
  // A picture that was picked where it lies was never copied, so there is only a small one of it.
  const blob = r?.ok ? await r.blob() : await api.browseThumb(path).catch(() => null);
  return blob && URL.createObjectURL(blob);
}

/** An attached picture. Asked for once; the oldest are let go. */
export function pictureOf(path: string): Promise<string | null> {
  const had = kept.get(path) ?? fetched(path);
  kept.delete(path);
  kept.set(path, had);
  if (kept.size > MAX_KEPT) {
    const [oldest, url] = kept.entries().next().value!;
    kept.delete(oldest);
    void url.then((u) => u && URL.revokeObjectURL(u));
  }
  return had;
}

export interface Shot { key?: string; name: string; path?: string; url?: string }

function Small({ shot, onOpen }: { shot: Shot; onOpen: () => void }) {
  const [url, setUrl] = useState<string | null | undefined>(shot.url);
  useEffect(() => {
    if (shot.url || !shot.path) return setUrl(shot.url);
    let live = true;
    void pictureOf(shot.path).then((u) => live && setUrl(u));
    return () => { live = false; };
  }, [shot.path, shot.url]);
  if (url === null) return <span className="tm-code-shot-gone" title={shot.path}>{shot.name}</span>;
  return <button type="button" className="tm-code-shot" aria-label={`Show ${shot.name} large`} onClick={onOpen}>{url && <img src={url} alt={shot.name} draggable={false} />}</button>;
}

/** Small pictures in a row. A press shows one large, and the arrow keys go to the next. */
export function Pictures({ shots, foot }: { shots: Shot[]; foot?: (shot: Shot) => React.ReactNode }) {
  const [at, setAt] = useState<number | null>(null);
  return (
    <>
      {shots.map((s, i) => <span key={s.key ?? s.path ?? s.name} className="tm-code-shot-box"><Small shot={s} onOpen={() => setAt(i)} />{foot?.(s)}</span>)}
      {at !== null && shots[at] && <Large shots={shots} at={at} onAt={setAt} />}
    </>
  );
}

function Large({ shots, at, onAt }: { shots: Shot[]; at: number; onAt: (at: number | null) => void }) {
  const box = useRef<HTMLDialogElement>(null);
  const [url, setUrl] = useState<string | null>(null);
  const shot = shots[at]!;
  useLayoutEffect(() => { box.current?.showModal(); }, []);
  useEffect(() => {
    const el = box.current;
    return () => el?.close();
  }, []);
  useEffect(() => {
    if (shot.url || !shot.path) return setUrl(shot.url ?? null);
    let live = true;
    void pictureOf(shot.path).then((u) => live && setUrl(u));
    return () => { live = false; };
  }, [shot]);
  const go = (by: number) => onAt((at + by + shots.length) % shots.length);
  return (
    <dialog ref={box} className="tm-code-large" aria-label={shot.name} data-testid="code-large"
      onCancel={(e) => { e.preventDefault(); onAt(null); }} onClick={(e) => { if (!(e.target as Element).closest("button, img")) onAt(null); }}
      onKeyDown={(e) => { e.stopPropagation(); if (shots.length > 1 && (e.key === "ArrowLeft" || e.key === "ArrowRight")) go(e.key === "ArrowLeft" ? -1 : 1); }}>
      <Grow of={box} />
      {url && <img src={url} alt={shot.name} />}
      <footer>
        {shots.length > 1 && <button type="button" className="tm-icon-btn" aria-label="The one before" onClick={() => go(-1)}><ChevronLeft size={16} aria-hidden /></button>}
        <span>{shot.name}</span>
        {shots.length > 1 && <button type="button" className="tm-icon-btn" aria-label="The next one" onClick={() => go(1)}><ChevronRight size={16} aria-hidden /></button>}
        <button type="button" className="tm-icon-btn" aria-label="Close" onClick={() => onAt(null)}><X size={16} aria-hidden /></button>
      </footer>
    </dialog>
  );
}

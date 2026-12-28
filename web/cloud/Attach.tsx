import { Check, RotateCw, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { touch } from "./feel";
import { packed, TooBig } from "./photo";

/** A file on its way to the computer, from the moment it is picked. */
export interface Going {
  key: string;
  name: string;
  /** The computer's name for it, once it is there. */
  id?: string;
  tile?: string;
  /** How much has left the phone, from 0 to 1. */
  part: number;
  problem?: string;
  /** It can never go, so it is not offered again. */
  never?: boolean;
  /** Ends when it is there, or could not be sent. */
  done: Promise<string | undefined>;
}

const MOST = 4;
let count = 0;

/** The files beside the composer. Each goes on its own, so a slow one holds up neither the others nor the typing. */
export function useFiles(client: TaskmasterClient) {
  const [files, setFiles] = useState<Going[]>([]);
  const kept = useRef(new Map<string, File>());
  // At most four files, ten small changes a second each, drawn in this row only.
  const change = useCallback((key: string, next: Partial<Going>) => setFiles((now) => now.map((f) => (f.key === key ? { ...f, ...next } : f))), []);

  const send = useCallback(async (key: string, file: File): Promise<string | undefined> => {
    try {
      const { name, data } = await packed(file, (tile) => change(key, { tile }));
      const doc = await client.sendFile(name, data, (part) => change(key, { part }));
      change(key, { id: doc.id, part: 1 });
      kept.current.delete(key);
      return doc.id;
    } catch (e) {
      change(key, { never: e instanceof TooBig, problem: e instanceof Error ? e.message : "Couldn’t send this file." });
      touch("bad");
      return undefined;
    }
  }, [client, change]);

  const add = useCallback((list: FileList | null, room: number) => {
    const picked = [...(list ?? [])].slice(0, Math.max(0, room));
    if (!picked.length) return;
    touch("tick");
    setFiles((now) => [...now, ...picked.map((file) => {
      const key = "f" + ++count;
      kept.current.set(key, file);
      return { key, name: file.name, part: 0, done: send(key, file) };
    })]);
  }, [send]);

  const retry = useCallback((key: string) => {
    const file = kept.current.get(key);
    if (file) change(key, { problem: undefined, part: 0, done: send(key, file) });
  }, [change, send]);

  const drop = useCallback((key: string) => {
    kept.current.delete(key);
    setFiles((now) => now.filter((f) => f.key !== key));
  }, []);

  /** Those another app shared are on the computer already. */
  const given = useCallback((list: { id: string; name: string }[]) =>
    setFiles((now) => [...now, ...list.map((f) => ({ ...f, key: "f" + ++count, part: 1, done: Promise.resolve(f.id) }))]), []);

  return { files, setFiles, add, retry, drop, given, room: MOST - files.length };
}

const R = 15;
const AROUND = 2 * Math.PI * R;

function Tile({ file, retry, drop }: { file: Going; retry?: () => void; drop?: () => void }) {
  const state = file.problem ? "failed" : file.id ? "there" : "going";
  const kind = file.name.split(".").pop()?.slice(0, 4).toUpperCase() ?? "";
  const percent = Math.round(file.part * 100);
  // The tick goes again once it was seen.
  const [fresh, setFresh] = useState(false);
  const was = useRef(state);
  useEffect(() => {
    if (was.current === "going" && state === "there") setFresh(true);
    was.current = state;
  }, [state]);
  useEffect(() => {
    if (!fresh) return;
    const timer = setTimeout(() => setFresh(false), 1400);
    return () => clearTimeout(timer);
  }, [fresh]);
  return (
    <li className="ph-tile" data-state={state} data-fresh={fresh || undefined}>
      <span className="ph-tile-face">
        {file.tile ? <img src={file.tile} alt="" draggable={false} /> : <b aria-hidden>{kind || "FILE"}</b>}
        {state !== "failed" && (
          <span
            className="ph-tile-veil"
            {...(state === "going" && { role: "progressbar", "aria-label": "Sending " + file.name, "aria-valuemin": 0, "aria-valuemax": 100, "aria-valuenow": percent })}
          >
            {/* Leaves from the bottom up, as the file does. */}
            <i style={{ transform: `scaleY(${1 - file.part})` }} />
            <svg viewBox="0 0 36 36" data-idle={file.part === 0 || (file.part === 1 && state === "going") || undefined} aria-hidden>
              <circle cx="18" cy="18" r={R} />
              <circle cx="18" cy="18" r={R} strokeDasharray={AROUND} strokeDashoffset={AROUND * (1 - Math.max(0.08, file.part))} />
            </svg>
            <Check size={20} strokeWidth={3} aria-hidden />
          </span>
        )}
        {state === "failed" && (!retry || file.never) && <X size={22} color="var(--danger)" aria-hidden />}
        {state === "failed" && retry && !file.never && <button type="button" className="ph-tile-again" aria-label={"Send " + file.name + " again"} onClick={retry}><RotateCw size={20} aria-hidden /></button>}
      </span>
      <span className="ph-tile-name">{file.never ? "Too big" : state === "failed" ? "Not sent" : file.name}</span>
      {drop && <button type="button" className="ph-tile-drop" aria-label={"Remove " + file.name} onClick={drop}><i><X size={13} strokeWidth={2.6} aria-hidden /></i></button>}
    </li>
  );
}

export function Tiles({ files, retry, drop }: { files: Going[]; retry?: (key: string) => void; drop?: (key: string) => void }) {
  const problem = files.find((f) => f.problem)?.problem;
  if (!files.length) return null;
  return (
    <div className="ph-files">
      <ul className="ph-going">{files.map((f) => <Tile key={f.key} file={f} retry={retry && (() => retry(f.key))} drop={drop && (() => drop(f.key))} />)}</ul>
      {problem && <p role="alert">{problem}</p>}
    </div>
  );
}

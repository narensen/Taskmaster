import { useEffect, useRef, useState } from "react";
import { filesAreHere } from "./filesHere";

interface Dropped { files: (files: FileList) => void; /** Where they lie on this computer. Only the desktop window knows. */ paths: (paths: string[]) => void }
type Listen = (name: string, cb: (e: { payload: { paths?: string[] } }) => void) => Promise<() => void>;

/** Files dropped anywhere in the window. True while some are held over it. A miss must not replace the app with the file. */
export function useDropped(does: Dropped, off = false): boolean {
  const [over, setOver] = useState(false);
  const now = useRef(does);
  now.current = does;
  useEffect(() => {
    if (off) return setOver(false);
    const holds = (e: DragEvent) => Boolean(e.dataTransfer?.types.includes("Files"));
    // A window that lies over the page takes its own files.
    const covered = () => Boolean(document.querySelector("dialog[open]"));
    const move = (e: DragEvent) => { if (holds(e)) { e.preventDefault(); if (!covered()) setOver(true); } };
    const leave = (e: DragEvent) => { if (!e.relatedTarget) setOver(false); };
    const drop = (e: DragEvent) => {
      setOver(false);
      if (!holds(e) || e.defaultPrevented) return;
      e.preventDefault();
      if (!covered() && e.dataTransfer!.files.length) now.current.files(e.dataTransfer!.files);
    };
    window.addEventListener("dragover", move);
    window.addEventListener("dragleave", leave);
    window.addEventListener("drop", drop);
    // The desktop window keeps the drop from the page and says where the files are instead.
    const listen = (window as unknown as { __TAURI__?: { event?: { listen: Listen } } }).__TAURI__?.event?.listen;
    let live = true;
    const ends: (() => void)[] = [];
    const hear: Listen = async (name, cb) => { const end = await listen!(name, (e) => { if (live) cb(e); }); if (live) ends.push(end); else end(); return end; };
    if (listen && filesAreHere()) {
      void hear("tauri://drag-enter", (e) => e.payload.paths?.length && !covered() && setOver(true)).catch(() => undefined);
      void hear("tauri://drag-leave", () => setOver(false)).catch(() => undefined);
      void hear("tauri://drag-drop", (e) => { setOver(false); if (e.payload.paths?.length && !covered()) now.current.paths(e.payload.paths); }).catch(() => undefined);
    }
    return () => {
      live = false;
      window.removeEventListener("dragover", move);
      window.removeEventListener("dragleave", leave);
      window.removeEventListener("drop", drop);
      for (const end of ends) end();
    };
  }, [off]);
  return over;
}

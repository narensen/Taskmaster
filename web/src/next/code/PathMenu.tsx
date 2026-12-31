import { useEffect, useState } from "react";
import { api } from "../../api";
import { mobileDownloads } from "../../fileLinks";
import { store } from "../store/clientStore";
import { complain } from "./codeStore";
import { Menu, type MenuItem } from "./Menu";
import { openInEditor, useEditor } from "./outside";

/** `src/a.ts:12` or `src/a.ts#L12`, the ways a place in a file is written. */
export function placeIn(text: string): { path: string; line?: number } {
  const [, path, line] = /^(.*?)(?:(?::|#L)(\d+).*)?$/.exec(text)!;
  return { path: path!.replace(/^\.\//, ""), line: line ? Number(line) : undefined };
}

/** The same few things to do with every path in the thread, wherever it stands. An element says its path with `data-file`. */
export function PathMenu({ cwd, onOpen }: { cwd: string; onOpen: (path: string, line?: number) => void }) {
  const editor = useEditor();
  const [at, setAt] = useState<{ x: number; y: number; path: string; line?: number } | null>(null);
  useEffect(() => {
    const ask = (e: MouseEvent) => {
      if (!(e.target instanceof Element) || !e.target.closest(".tm-code")) return;
      // Marked words want the usual menu, to be copied.
      if (window.getSelection()?.toString()) return;
      const href = e.target.closest("a.tm-md-link")?.getAttribute("href");
      const said = e.target.closest<HTMLElement>("[data-file]")?.dataset.file ?? (href && !/^(https?:|www\.|file:|mailto:|~)/i.test(href) ? decodeURIComponent(href) : null);
      if (!said) return;
      const place = placeIn(said);
      if (!place.path) return;
      e.preventDefault();
      // The keyboard's own menu key has no place of its own.
      const r = e.target.getBoundingClientRect();
      setAt({ x: e.clientX || r.left, y: e.clientY || r.bottom, ...place });
    };
    window.addEventListener("contextmenu", ask);
    return () => window.removeEventListener("contextmenu", ask);
  }, []);
  if (!at) return null;
  const inside = !at.path.startsWith("/") || at.path.startsWith(`${cwd}/`);
  const near = at.path.startsWith(`${cwd}/`) ? at.path.slice(cwd.length + 1) : at.path;
  const full = at.path.startsWith("/") ? at.path : `${cwd}/${at.path}`;
  const copy = (text: string) => () => void navigator.clipboard?.writeText(text).then(() => store.pushNotice("Copied."));
  const items: MenuItem[] = [
    ...(inside ? [{ label: "Open here", run: () => onOpen(near, at.line) }] : []),
    ...(editor ? [{ label: `Open in ${editor}${at.line ? `, line ${at.line}` : ""}`, run: () => openInEditor(full, at.line) }] : []),
    ...(mobileDownloads() ? [] : [{ label: "Show in the folder", run: () => void api.open({ path: full, reveal: true }).catch((e) => complain(e, "The folder did not open.")) }]),
    { label: "Copy the path", run: copy(near + (at.line ? `:${at.line}` : "")) },
    ...(inside ? [{ label: "Copy the whole path", run: copy(full) }] : []),
  ];
  return <Menu at={at} title={near} items={items} onClose={() => setAt(null)}><p className="tm-code-menu-says tm-mono">{near}{at.line ? `:${at.line}` : ""}</p></Menu>;
}

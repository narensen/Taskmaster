import type { BrowseEntry } from "../../api";

export type FileKind = "picture" | "video" | "sound" | "sheet" | "slides" | "text" | "pdf" | "archive" | "code" | "other";
const KINDS: [FileKind, string][] = [
  ["picture", "png jpg jpeg webp gif svg bmp avif heic tif tiff"],
  ["video", "mp4 mkv webm mov avi m4v"],
  ["sound", "mp3 wav ogg flac m4a opus"],
  ["sheet", "xlsx xls ods csv tsv"],
  ["slides", "pptx ppt odp key"],
  ["pdf", "pdf"],
  ["text", "txt md doc docx odt rtf epub"],
  ["archive", "zip tar gz xz 7z rar zst deb appimage iso"],
  ["code", "json js ts tsx jsx py rs go c h cpp java sh html css toml yaml yml xml sql ipynb"],
];
const BY_EXT = new Map(KINDS.flatMap(([kind, exts]) => exts.split(" ").map((e) => [e, kind] as const)));

export function extOf(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot > 0 && name.length - dot <= 9 ? name.slice(dot + 1).toLowerCase() : "";
}
export const kindOf = (name: string): FileKind => BY_EXT.get(extOf(name)) ?? "other";
/** Only these can have a small picture, so nothing else is asked for. */
export const mayHavePicture = (name: string) => ["picture", "video", "pdf"].includes(kindOf(name)) && extOf(name) !== "svg";

export function sizeText(bytes: number): string {
  if (bytes < 1000) return `${bytes} B`;
  const units = ["kB", "MB", "GB", "TB"];
  let n = bytes / 1000;
  let i = 0;
  while (n >= 999.5 && i < units.length - 1) { n /= 1000; i++; }
  return `${n < 9.95 ? n.toFixed(1).replace(/\.0$/, "") : Math.round(n)} ${units[i]}`;
}

export function whenText(seconds: number, now = new Date()): string {
  if (!seconds) return "";
  const at = new Date(seconds * 1000);
  const start = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const days = Math.round((start(now) - start(at)) / 86_400_000);
  if (days === 0) return at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  if (days === 1) return "Yesterday";
  if (days > 1 && days < 7) return at.toLocaleDateString([], { weekday: "long" });
  return at.toLocaleDateString([], { day: "numeric", month: "short", ...(at.getFullYear() !== now.getFullYear() && { year: "numeric" }) });
}

export type SortBy = "new" | "name" | "size";
const byName = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

/** Folders by name, then the files in the order asked for. */
export function arrange(entries: BrowseEntry[], query: string, sort: SortBy): { folders: BrowseEntry[]; files: BrowseEntry[] } {
  const q = query.trim().toLowerCase();
  const hits = q ? entries.filter((e) => e.name.toLowerCase().includes(q)) : entries;
  const name = (a: BrowseEntry, b: BrowseEntry) => byName.compare(a.name, b.name);
  const order = sort === "name" ? name : sort === "size" ? (a: BrowseEntry, b: BrowseEntry) => b.size - a.size || name(a, b) : (a: BrowseEntry, b: BrowseEntry) => b.modified - a.modified || name(a, b);
  return { folders: hits.filter((e) => e.dir).sort(name), files: hits.filter((e) => !e.dir).sort(order) };
}

/** The way down to a folder, from the home folder when it lies inside it. */
export function crumbs(path: string, home: string): { name: string; path: string }[] {
  const inside = path === home || path.startsWith(`${home}/`);
  const out = [inside ? { name: "Home", path: home } : { name: "Computer", path: "/" }];
  let at = inside ? home : "";
  for (const part of path.slice(inside ? home.length : 0).split("/").filter(Boolean)) {
    at += `/${part}`;
    out.push({ name: part, path: at });
  }
  return out;
}

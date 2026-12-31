import { useEffect, useState } from "react";
import { api } from "../../api";
import { mobileDownloads } from "../../fileLinks";
import { complain } from "./codeStore";

let known: Promise<string | null> | null = null;

/** The name of the person's editor. Null when there is none, or when the app is open on a phone. */
export function useEditor(): string | null {
  const [name, setName] = useState<string | null>(null);
  useEffect(() => {
    if (mobileDownloads()) return;
    let live = true;
    known ??= api.editors().then((e) => (e.default === "files" ? null : e.editors.find((x) => x.id === e.default)?.name ?? null));
    known.then((n) => live && setName(n), () => { known = null; });
    return () => { live = false; };
  }, []);
  return name;
}

export const openInEditor = (path: string, line?: number) => void api.open({ path, line }).catch((e) => complain(e, "The editor did not open."));

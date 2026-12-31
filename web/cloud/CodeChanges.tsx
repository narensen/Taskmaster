import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronRight } from "lucide-react";
import type { CodeThread, Diffed } from "../src/next/code/codeApi";
import { byFile } from "../src/next/code/threadLog";
import type { CodeCalls } from "./code";
import { Count } from "./CodeTurn";
import { Sheet } from "./Sheet";

/** More lines than this are for a bigger screen, until somebody asks. */
const SHOW = 300;

/** Changed lines with their numbers. Long lines go to the side, so that code keeps its shape. */
export function Patch({ patch }: { patch: string }) {
  const [all, setAll] = useState(false);
  const lines = useMemo(() => {
    const out: { kind: "add" | "del" | "ctx" | "gap"; no?: number; text: string }[] = [];
    let was = 1;
    let now = 1;
    let begun = !/^@@ /m.test(patch);
    for (const line of patch.replace(/\n$/, "").split("\n")) {
      const at = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@ ?(.*)$/.exec(line);
      if (at) { was = Number(at[1]); now = Number(at[2]); begun = true; out.push({ kind: "gap", text: at[3] || "…" }); continue; }
      if (!begun || line.startsWith("\\")) continue;
      if (line.startsWith("+")) out.push({ kind: "add", no: now++, text: line.slice(1) });
      else if (line.startsWith("-")) out.push({ kind: "del", no: was++, text: line.slice(1) });
      else { out.push({ kind: "ctx", no: now++, text: line.slice(1) }); was++; }
    }
    return out;
  }, [patch]);
  if (!lines.length) return <p className="cloud-muted pc-note">There are no lines to show.</p>;
  return (
    <div className="pc-patch">
      <div>{(all ? lines : lines.slice(0, SHOW)).map((l, i) => <div key={i} data-kind={l.kind}><i>{l.no}</i><code>{l.kind === "add" ? <span className="ph-only-read">Added: </span> : l.kind === "del" ? <span className="ph-only-read">Removed: </span> : null}{l.text || " "}</code></div>)}</div>
      {!all && lines.length > SHOW && <button type="button" className="ph-quiet" onClick={() => setAll(true)}>{lines.length - SHOW} more lines</button>}
    </div>
  );
}

export function CodeChanges({ calls, thread, turn, path, close }: { calls: CodeCalls; thread: CodeThread; turn: number | null; path?: string; close: () => void }) {
  const [diff, setDiff] = useState<Diffed>();
  const [problem, setProblem] = useState("");
  const [open, setOpen] = useState<Record<string, boolean>>(path ? { [path]: true } : {});
  const body = useRef<HTMLDivElement>(null);
  useEffect(() => {
    let live = true;
    calls.diff(thread.id, turn).then((d) => { if (live) { setDiff(d); if (!path && d.files.length === 1) setOpen({ [d.files[0]!.path]: true }); } }, (e: Error) => live && setProblem(e.message));
    return () => { live = false; };
  }, [calls, thread.id, turn, path, thread.changed]);
  useEffect(() => { if (diff && path) body.current?.querySelector(`[data-path="${CSS.escape(path)}"]`)?.scrollIntoView({ block: "start" }); }, [Boolean(diff), path]); // eslint-disable-line react-hooks/exhaustive-deps
  const patches = useMemo(() => byFile(diff?.patch ?? ""), [diff]);
  return (
    <Sheet title={turn ? "Changes of this message" : "Changes"} close={close} className="pc-changes">
      <div ref={body}>
        {problem && <p className="ph-note cloud-error" role="alert">{problem}</p>}
        {!diff && !problem && <p className="cloud-empty" role="status">Reading the changes…</p>}
        {diff?.why && <p className="ph-note">{diff.why}</p>}
        {diff && !diff.why && !diff.files.length && <p className="cloud-empty">No files were changed.</p>}
        {diff?.files.map((f) => (
          <section key={f.path} data-path={f.path}>
            <button type="button" className="pc-file" aria-expanded={Boolean(open[f.path])} onClick={() => setOpen({ ...open, [f.path]: !open[f.path] })}>
              <ChevronRight size={16} aria-hidden /><span><strong>{f.path.split("/").pop()}</strong><small>{f.path.split("/").slice(0, -1).join("/") || (f.status === "added" ? "New" : f.status === "deleted" ? "Deleted" : "")}</small></span><Count added={f.added} removed={f.removed} />
            </button>
            {open[f.path] && (f.binary ? <p className="ph-note">This is not text, so there are no lines to show.</p> : patches.has(f.path) ? <Patch patch={patches.get(f.path)!} /> : <p className="ph-note">This one is too long for the phone. Look at it on the computer.</p>)}
          </section>
        ))}
      </div>
    </Sheet>
  );
}

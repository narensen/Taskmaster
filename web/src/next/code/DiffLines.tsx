import { memo, useMemo, useState } from "react";
import { computeIntralineMap, DiffCodeText, parseSinglePatch, useDiffTokens } from "../../components/CodeDiff";

/** A generated file may have a hundred thousand lines. Nobody reads them all. */
const SHOW = 700;

/** The changed lines of one file. A press on a line number hands the line to `onLine`. */
export const DiffLines = memo(function DiffLines({ path, patch, onLine }: { path: string; patch: string; onLine?: (line: number) => void }) {
  const [all, setAll] = useState(false);
  const every = useMemo(() => {
    const lines = parseSinglePatch(patch);
    // Some engines send the lines without the line that says where they are.
    return lines.length ? lines : parseSinglePatch(`@@ -1 +1 @@\n${patch}`);
  }, [patch]);
  const lines = useMemo(() => (all || every.length <= SHOW ? every : every.slice(0, SHOW)), [every, all]);
  const tokens = useDiffTokens(path, lines);
  const intra = useMemo(() => computeIntralineMap(lines), [lines]);
  if (!lines.length) return <p className="tm-code-nodiff">There are no lines to show, as in a picture or an empty file.</p>;
  return (
    <div className="tm-code-diff tm-mono" role="table" aria-label={`Changes in ${path}`}>
      <div role="rowgroup">
        {lines.map((l, i) => {
          // At the top of a file there is nothing left out.
          if (l.kind === "hunk" && i === 0 && (lines[1]?.new ?? lines[1]?.old) === 1) return null;
          if (l.kind === "hunk") return <div key={i} role="row" className="tm-dl is-hunk"><span role="cell">{/@@ .*? @@ ?(.*)$/.exec(l.text)?.[1] || "…"}</span></div>;
          const at = l.new ?? l.old;
          return (
            <div key={i} role="row" className={`tm-dl is-${l.kind}`}>
              {onLine && at ? <button type="button" tabIndex={-1} className="tm-dl-no" aria-label={`Write about line ${at}`} onClick={() => onLine(at)}>{at}</button> : <span className="tm-dl-no" role="cell">{at}</span>}
              <span className="tm-dl-code" role="cell"><span className="sr-only">{l.kind === "add" ? "Added: " : l.kind === "del" ? "Removed: " : ""}</span><DiffCodeText text={l.text} tokens={tokens?.get(i)} intra={intra.get(i)} kind={l.kind} /></span>
            </div>
          );
        })}
      </div>
      {lines.length < every.length && <button type="button" className="tm-btn-text" onClick={() => setAll(true)}>Show {every.length - lines.length} more lines</button>}
    </div>
  );
});

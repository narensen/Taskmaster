// Shared dark/light syntax-highlighted diff renderer with Unified & Split (side-by-side) modes
// and word-level intraline highlights. Reuses Taskmaster's lean 14-grammar Shiki engine lazily
// (`../files/highlight`) so zero heavy grammar bundles load on cold run open.

import { useEffect, useMemo, useState, type ReactNode } from "react";
import type { ThemedToken } from "../files/highlight";

export type DiffStyle = "unified" | "split";

export interface DiffLine {
  kind: "add" | "del" | "ctx" | "hunk";
  text: string;
  old?: number;
  new?: number;
}

export interface SplitDiffRow {
  kind: "hunk" | "pair";
  hunkText?: string;
  left?: DiffLine;
  right?: DiffLine;
  leftIdx?: number;
  rightIdx?: number;
}

/** Build side-by-side paired rows from unified diff lines, pairing consecutive del/add runs. */
export function buildSplitRows(lines: DiffLine[]): SplitDiffRow[] {
  const rows: SplitDiffRow[] = [];
  let i = 0;
  while (i < lines.length) {
    const cur = lines[i]!;
    if (cur.kind === "hunk") {
      rows.push({ kind: "hunk", hunkText: cur.text });
      i++;
      continue;
    }
    if (cur.kind === "ctx") {
      rows.push({ kind: "pair", left: cur, right: cur, leftIdx: i, rightIdx: i });
      i++;
      continue;
    }
    const dels: { line: DiffLine; idx: number }[] = [];
    const adds: { line: DiffLine; idx: number }[] = [];
    while (i < lines.length && lines[i]!.kind === "del") {
      dels.push({ line: lines[i]!, idx: i });
      i++;
    }
    while (i < lines.length && lines[i]!.kind === "add") {
      adds.push({ line: lines[i]!, idx: i });
      i++;
    }
    const count = Math.max(dels.length, adds.length);
    for (let k = 0; k < count; k++) {
      rows.push({
        kind: "pair",
        left: dels[k]?.line,
        leftIdx: dels[k]?.idx,
        right: adds[k]?.line,
        rightIdx: adds[k]?.idx,
      });
    }
  }
  return rows;
}

/** Compute intraline changed span [start, end) via common prefix/suffix for paired del/add lines. */
export function intralineRange(a: string, b: string): { aSpan: [number, number] | null; bSpan: [number, number] | null } {
  if (!a || !b || a === b || a.length > 800 || b.length > 800) return { aSpan: null, bSpan: null };
  let start = 0;
  const minLen = Math.min(a.length, b.length);
  while (start < minLen && a.charCodeAt(start) === b.charCodeAt(start)) start++;
  let endA = a.length;
  let endB = b.length;
  while (endA > start && endB > start && a.charCodeAt(endA - 1) === b.charCodeAt(endB - 1)) {
    endA--;
    endB--;
  }
  // Only highlight when at least part of the line stayed identical (avoid painting full lines).
  if (start === 0 && endA === a.length && endB === b.length) return { aSpan: null, bSpan: null };
  return {
    aSpan: endA > start ? [start, endA] : null,
    bSpan: endB > start ? [start, endB] : null,
  };
}

/** Map each unified line index to its intraline changed span when paired with a sibling del/add. */
export function computeIntralineMap(lines: DiffLine[]): Map<number, [number, number]> {
  const map = new Map<number, [number, number]>();
  let i = 0;
  while (i < lines.length) {
    if (lines[i]!.kind !== "del") {
      i++;
      continue;
    }
    const delStart = i;
    while (i < lines.length && lines[i]!.kind === "del") i++;
    const delEnd = i;
    const addStart = i;
    while (i < lines.length && lines[i]!.kind === "add") i++;
    const addEnd = i;
    const pairs = Math.min(delEnd - delStart, addEnd - addStart);
    for (let k = 0; k < pairs; k++) {
      const dIdx = delStart + k;
      const aIdx = addStart + k;
      const { aSpan, bSpan } = intralineRange(lines[dIdx]!.text, lines[aIdx]!.text);
      if (aSpan) map.set(dIdx, aSpan);
      if (bSpan) map.set(aIdx, bSpan);
    }
  }
  return map;
}

/** Lazily syntax-highlight diff code lines for `path` using the app's lean Shiki highlighter. */
export function useDiffTokens(path: string, lines: DiffLine[]): Map<number, ThemedToken[]> | null {
  const codeLines = useMemo(() => {
    const indices: number[] = [];
    const texts: string[] = [];
    // Cap syntax highlighting per file so massive generated diffs stay instant.
    const max = Math.min(lines.length, 600);
    for (let i = 0; i < max; i++) {
      const l = lines[i]!;
      if (l.kind !== "hunk") {
        indices.push(i);
        texts.push(l.text);
      }
    }
    return { indices, joined: texts.join("\n") };
  }, [lines]);

  const [tokens, setTokens] = useState<Map<number, ThemedToken[]> | null>(null);

  useEffect(() => {
    if (!codeLines.indices.length) {
      setTokens(null);
      return;
    }
    let alive = true;
    void import("../files/highlight")
      .then(({ tokenize }) => tokenize(codeLines.joined, path))
      .then((res) => {
        if (!alive) return;
        if (!res) {
          setTokens(null);
          return;
        }
        const map = new Map<number, ThemedToken[]>();
        for (let k = 0; k < codeLines.indices.length && k < res.length; k++) {
          map.set(codeLines.indices[k]!, res[k]!);
        }
        setTokens(map);
      })
      .catch(() => {
        if (alive) setTokens(null);
      });
    return () => {
      alive = false;
    };
  }, [path, codeLines]);

  return tokens;
}

function escapeRe(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function renderWithFind(text: string, find: string): ReactNode {
  if (!find) return text;
  const parts = text.split(new RegExp(`(${escapeRe(find)})`, "gi"));
  return parts.map((p, i) => (i % 2 ? <mark key={i}>{p}</mark> : p));
}

function renderTokenSlice(content: string, style: React.CSSProperties | undefined, find: string, key: string): ReactNode {
  if (!content) return null;
  const body = renderWithFind(content, find);
  return style ? (
    <span key={key} style={style}>
      {body}
    </span>
  ) : (
    <span key={key}>{body}</span>
  );
}

/** Render one diff code line with optional Shiki tokens, intraline span highlight, and find marks. */
export function DiffCodeText({
  text,
  tokens,
  intra,
  kind,
  find = "",
}: {
  text: string;
  tokens?: ThemedToken[] | null;
  intra?: [number, number] | null;
  kind: "add" | "del" | "ctx";
  find?: string;
}) {
  if (!text) return <>{" "}</>;

  const intraClass = kind === "add" ? "diff-intra-add" : kind === "del" ? "diff-intra-del" : "";

  if (!tokens || tokens.length === 0) {
    if (!intra || !intraClass) return <>{renderWithFind(text, find)}</>;
    const [s, e] = intra;
    return (
      <>
        {renderWithFind(text.slice(0, s), find)}
        <span className={intraClass}>{renderWithFind(text.slice(s, e), find)}</span>
        {renderWithFind(text.slice(e), find)}
      </>
    );
  }

  let offset = 0;
  const nodes: ReactNode[] = [];
  for (let i = 0; i < tokens.length; i++) {
    const t = tokens[i]!;
    const len = t.content.length;
    const tokStart = offset;
    const tokEnd = offset + len;
    offset = tokEnd;
    const style: React.CSSProperties | undefined =
      t.color || t.fontStyle
        ? {
            color: t.color,
            fontStyle: t.fontStyle && (t.fontStyle & 1) ? "italic" : undefined,
            fontWeight: t.fontStyle && (t.fontStyle & 2) ? 600 : undefined,
          }
        : undefined;

    if (!intra || !intraClass || tokEnd <= intra[0] || tokStart >= intra[1]) {
      nodes.push(renderTokenSlice(t.content, style, find, `${i}`));
      continue;
    }

    const hitStart = Math.max(tokStart, intra[0]) - tokStart;
    const hitEnd = Math.min(tokEnd, intra[1]) - tokStart;
    if (hitStart > 0) {
      nodes.push(renderTokenSlice(t.content.slice(0, hitStart), style, find, `${i}a`));
    }
    nodes.push(
      <span key={`${i}b`} className={intraClass} style={style}>
        {renderWithFind(t.content.slice(hitStart, hitEnd), find)}
      </span>,
    );
    if (hitEnd < len) {
      nodes.push(renderTokenSlice(t.content.slice(hitEnd), style, find, `${i}c`));
    }
  }
  return <>{nodes}</>;
}

/** Parse a single-file unified diff patch string into DiffLine entries. */
export function parseSinglePatch(patch: string): DiffLine[] {
  const lines: DiffLine[] = [];
  let oldN = 0;
  let newN = 0;
  for (const raw of patch.split("\n")) {
    if (
      raw.startsWith("diff --git ") ||
      raw.startsWith("index ") ||
      raw.startsWith("--- ") ||
      raw.startsWith("+++ ") ||
      raw.startsWith("new file") ||
      raw.startsWith("deleted file") ||
      raw.startsWith("similarity") ||
      raw.startsWith("rename ") ||
      raw.startsWith("old mode") ||
      raw.startsWith("new mode") ||
      raw === "\\ No newline at end of file"
    ) {
      continue;
    }
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@(.*)$/.exec(raw);
    if (hunk) {
      oldN = Number(hunk[1]);
      newN = Number(hunk[2]);
      lines.push({ kind: "hunk", text: raw });
    } else if (raw.startsWith("+")) {
      lines.push({ kind: "add", text: raw.slice(1), new: newN++ });
    } else if (raw.startsWith("-")) {
      lines.push({ kind: "del", text: raw.slice(1), old: oldN++ });
    } else if (raw.startsWith(" ")) {
      lines.push({ kind: "ctx", text: raw.slice(1), old: oldN++, new: newN++ });
    }
  }
  return lines;
}

/** Toggle segmented control between Unified and Split diff layouts. */
export function DiffStyleToggle({
  value,
  onChange,
}: {
  value: DiffStyle;
  onChange: (next: DiffStyle) => void;
}) {
  return (
    <div className="seg diff-style-seg" role="radiogroup" aria-label="Diff layout" data-testid="diff-style-toggle">
      <button
        type="button"
        role="radio"
        aria-checked={value === "unified"}
        className={value === "unified" ? "on" : ""}
        onClick={() => onChange("unified")}
      >
        Unified
      </button>
      <button
        type="button"
        role="radio"
        aria-checked={value === "split"}
        className={value === "split" ? "on" : ""}
        onClick={() => onChange("split")}
      >
        Split
      </button>
    </div>
  );
}

/** Standalone light/dark syntax-highlighted patch viewer used by FilesPanel (replaces @pierre/diffs). */
export function SingleFileDiff({
  path,
  patch,
  style = "unified",
  find = "",
}: {
  path: string;
  patch: string;
  style?: DiffStyle;
  find?: string;
}) {
  const lines = useMemo(() => parseSinglePatch(patch), [patch]);
  const tokens = useDiffTokens(path, lines);
  const intra = useMemo(() => computeIntralineMap(lines), [lines]);
  const splitRows = useMemo(() => (style === "split" ? buildSplitRows(lines) : []), [lines, style]);

  if (!lines.length) {
    return <div className="tab-empty">No textual diff hunks for {path.split("/").pop()}.</div>;
  }

  if (style === "split") {
    return (
      <div className="code-diff code-diff-split" data-testid="code-diff" data-diff-style="split">
        <table className="diff-split-table">
          <tbody>
            {splitRows.map((row, idx) =>
              row.kind === "hunk" ? (
                <tr key={idx} className="dl hunk">
                  <td colSpan={4} className="hunk">
                    {row.hunkText}
                  </td>
                </tr>
              ) : (
                <tr key={idx} className="dl-split-row">
                  <td className={`gutter ${row.left ? row.left.kind : "empty"}`}>{row.left?.old ?? ""}</td>
                  <td className={`code-cell split-half ${row.left ? row.left.kind : "empty"}`}>
                    {row.left && (
                      <>
                        <span className="sign">{row.left.kind === "del" ? "−" : " "}</span>
                        <DiffCodeText
                          text={row.left.text}
                          tokens={row.leftIdx !== undefined ? tokens?.get(row.leftIdx) : null}
                          intra={row.leftIdx !== undefined ? intra.get(row.leftIdx) : null}
                          kind={row.left.kind === "hunk" ? "ctx" : row.left.kind}
                          find={find}
                        />
                      </>
                    )}
                  </td>
                  <td className={`gutter split-mid ${row.right ? row.right.kind : "empty"}`}>{row.right?.new ?? ""}</td>
                  <td className={`code-cell split-half ${row.right ? row.right.kind : "empty"}`}>
                    {row.right && (
                      <>
                        <span className="sign">{row.right.kind === "add" ? "+" : " "}</span>
                        <DiffCodeText
                          text={row.right.text}
                          tokens={row.rightIdx !== undefined ? tokens?.get(row.rightIdx) : null}
                          intra={row.rightIdx !== undefined ? intra.get(row.rightIdx) : null}
                          kind={row.right.kind === "hunk" ? "ctx" : row.right.kind}
                          find={find}
                        />
                      </>
                    )}
                  </td>
                </tr>
              ),
            )}
          </tbody>
        </table>
      </div>
    );
  }

  return (
    <div className="code-diff code-diff-unified" data-testid="code-diff" data-diff-style="unified">
      <table className="diff-lines">
        <tbody>
          {lines.map((l, idx) => (
            <tr key={idx} className={`dl ${l.kind}`}>
              {l.kind === "hunk" ? (
                <td colSpan={3} className="hunk">
                  {l.text}
                </td>
              ) : (
                <>
                  <td className="gutter">{l.old ?? ""}</td>
                  <td className="gutter">{l.new ?? ""}</td>
                  <td className="code-cell">
                    <span className="sign">{l.kind === "add" ? "+" : l.kind === "del" ? "−" : " "}</span>
                    <DiffCodeText
                      text={l.text}
                      tokens={tokens?.get(idx)}
                      intra={intra.get(idx)}
                      kind={l.kind}
                      find={find}
                    />
                  </td>
                </>
              )}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

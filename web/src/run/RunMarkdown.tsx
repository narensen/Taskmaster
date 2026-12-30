// Safe Markdown for the run transcript, summaries and reasoning. Every piece of prose goes
// through Rich so file paths stay linked and secrets stay masked; only the structural
// Markdown (headings, lists, quotes, code fences, tables, inline emphasis) is interpreted.

import { Fragment, memo, useMemo, useRef, type ReactNode } from "react";
import { ExternalLink, KnownPath, Rich, looksLikePath } from "../paths";

type RunMdBlock =
  | { kind: "code"; lang: string; code: string }
  | { kind: "hr" }
  | { kind: "heading"; level: number; text: string }
  | { kind: "quote"; lines: string[] }
  | { kind: "table"; headers: string[]; rows: string[][] }
  | { kind: "ul"; items: string[] }
  | { kind: "ol"; items: string[] }
  | { kind: "p"; lines: string[] };

interface RunMdParseState {
  raw: string;
  frozenEnd: number;
  frozenPrefix: string;
  frozen: RunMdBlock[];
  open: RunMdBlock[];
  blocks: RunMdBlock[];
}

interface ScannedLine {
  text: string;
  start: number;
}

const HR_RE = /^\s*(?:---+|===+|\*\*\*+)\s*$/;
const HEADING_RE = /^(#{1,4})\s+(.+)$/;
const HEADING_START_RE = /^(#{1,4})\s+/;
const QUOTE_RE = /^\s*>\s?/;
const UL_RE = /^\s*[-*+]\s+/;
const OL_RE = /^\s*\d+[.)]\s+/;
const SEP_CELL_RE = /^:?-{2,}:?$/;

function inlineNodes(text: string, prefix: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  const pattern =
    /(\*\*(?!\*)([^*\n]+?)(?<!\*)\*\*|~~([^~\n]+?)~~|`([^`\n]+?)`|\[([^\]\n]+)\]\(([^\s)]+)\)|(?<!\*)\*(?!\*)([^*\s](?:[^*\n]*?[^*\s])?)\*(?!\*))/g;
  let last = 0;
  let key = 0;
  let match: RegExpExecArray | null;

  while ((match = pattern.exec(text)) !== null) {
    const before = text.slice(last, match.index);
    if (before) nodes.push(<Rich key={`${prefix}-t-${key++}`} text={before} />);
    if (match[2] !== undefined) {
      nodes.push(
        <strong key={`${prefix}-b-${key++}`}>
          {inlineNodes(match[2], `${prefix}-b-${key}`)}
        </strong>,
      );
    } else if (match[3] !== undefined) {
      nodes.push(
        <del key={`${prefix}-s-${key++}`}>
          {inlineNodes(match[3], `${prefix}-s-${key}`)}
        </del>,
      );
    } else if (match[4] !== undefined) {
      nodes.push(
        <code key={`${prefix}-c-${key++}`} className="run-md-code">
          <Rich text={match[4]} />
        </code>,
      );
    } else if (match[5] !== undefined && match[6] !== undefined) {
      const href = match[6];
      const label = inlineNodes(match[5], `${prefix}-l-${key}`);
      if (/^(?:https?:\/\/|file:\/\/|www\.)/i.test(href)) {
        nodes.push(
          <ExternalLink key={`${prefix}-a-${key++}`} href={href}>
            {label}
          </ExternalLink>,
        );
      } else if (!/^[a-z][a-z0-9+.-]*:(?!\d+(?::\d+)?$)/i.test(href) && looksLikePath(href)) {
        nodes.push(<KnownPath key={`${prefix}-p-${key++}`} path={href} />);
      } else {
        nodes.push(<Fragment key={`${prefix}-label-${key++}`}>{label}</Fragment>);
      }
    } else if (match[7] !== undefined) {
      nodes.push(
        <em key={`${prefix}-i-${key++}`}>
          {inlineNodes(match[7], `${prefix}-i-${key}`)}
        </em>,
      );
    }
    last = match.index + match[0].length;
  }
  const tail = text.slice(last);
  if (tail) nodes.push(<Rich key={`${prefix}-t-${key++}`} text={tail} />);
  return nodes;
}

function renderInline(text: string, prefix: string): ReactNode {
  return inlineNodes(text, prefix);
}

function splitTableRow(line: string): string[] {
  return line
    .trim()
    .replace(/^\|/, "")
    .replace(/\|$/, "")
    .split("|")
    .map((cell) => cell.trim());
}

function isTableSeparator(line: string): boolean {
  const cells = splitTableRow(line);
  return cells.length > 0 && cells.every((cell) => SEP_CELL_RE.test(cell));
}

function isBlockStart(lines: ScannedLine[], index: number): boolean {
  const line = lines[index]?.text ?? "";
  return (
    !line.trim() ||
    line.trimStart().startsWith("```") ||
    HEADING_START_RE.test(line) ||
    QUOTE_RE.test(line) ||
    UL_RE.test(line) ||
    OL_RE.test(line) ||
    HR_RE.test(line) ||
    (line.includes("|") && index + 1 < lines.length && isTableSeparator(lines[index + 1]?.text ?? ""))
  );
}

function scanLines(text: string, from: number): ScannedLine[] {
  const lines: ScannedLine[] = [];
  let pos = from;
  const len = text.length;

  while (true) {
    const nl = text.indexOf("\n", pos);
    if (nl === -1) {
      lines.push({ text: text.slice(pos), start: pos });
      break;
    }
    const end = nl > pos && text.charCodeAt(nl - 1) === 13 ? nl - 1 : nl;
    lines.push({ text: text.slice(pos, end), start: pos });
    pos = nl + 1;
    if (pos === len) {
      lines.push({ text: "", start: len });
      break;
    }
  }

  return lines;
}

function parseRunTail(
  text: string,
  from: number,
  baseFrozen: RunMdBlock[],
): { frozenEnd: number; frozen: RunMdBlock[]; open: RunMdBlock[] } {
  const lines = scanLines(text, from);
  const m = lines.length;
  let frozenEnd = from;
  let addedFrozen: RunMdBlock[] | null = null;
  const open: RunMdBlock[] = [];
  let freezing = true;
  let i = 0;

  const emit = (block: RunMdBlock, closed: boolean, nextIndex: number) => {
    if (freezing && closed) {
      if (!addedFrozen) addedFrozen = [];
      addedFrozen.push(block);
      frozenEnd = nextIndex < m ? lines[nextIndex]!.start : text.length;
    } else {
      freezing = false;
      open.push(block);
    }
  };

  while (i < m) {
    const line = lines[i]!.text;

    if (line.trimStart().startsWith("```")) {
      const lang = line.trimStart().slice(3).trim();
      const codeLines: string[] = [];
      i++;
      while (i < m && !lines[i]!.text.trimStart().startsWith("```")) {
        codeLines.push(lines[i]!.text);
        i++;
      }
      const closedFence = i < m;
      if (closedFence) i++;
      emit({ kind: "code", lang, code: codeLines.join("\n") }, closedFence && i <= m - 1, i);
      continue;
    }

    if (!line.trim()) {
      i++;
      if (freezing && i <= m - 1) {
        frozenEnd = lines[i]!.start;
      } else {
        freezing = false;
      }
      continue;
    }

    if (HR_RE.test(line)) {
      i++;
      emit({ kind: "hr" }, i <= m - 1, i);
      continue;
    }

    const heading = line.match(HEADING_RE);
    if (heading && heading[2]) {
      const level = Math.min(6, heading[1]!.length);
      i++;
      emit({ kind: "heading", level, text: heading[2] }, i <= m - 1, i);
      continue;
    }

    if (QUOTE_RE.test(line)) {
      const quoteLines: string[] = [];
      while (i < m && QUOTE_RE.test(lines[i]!.text)) {
        quoteLines.push(lines[i]!.text.replace(QUOTE_RE, ""));
        i++;
      }
      emit({ kind: "quote", lines: quoteLines }, i < m - 1, i);
      continue;
    }

    if (
      line.includes("|") &&
      i + 1 < m &&
      lines[i + 1]!.text.includes("|") &&
      isTableSeparator(lines[i + 1]!.text)
    ) {
      const headers = splitTableRow(line);
      i += 2;
      const rows: string[][] = [];
      while (i < m && lines[i]!.text.includes("|") && lines[i]!.text.trim()) {
        rows.push(splitTableRow(lines[i]!.text));
        i++;
      }
      emit({ kind: "table", headers, rows }, i < m - 1, i);
      continue;
    }

    if (UL_RE.test(line)) {
      const items: string[] = [];
      while (i < m && UL_RE.test(lines[i]!.text)) {
        items.push(lines[i]!.text.replace(UL_RE, ""));
        i++;
      }
      emit({ kind: "ul", items }, i < m - 1, i);
      continue;
    }

    if (OL_RE.test(line)) {
      const items: string[] = [];
      while (i < m && OL_RE.test(lines[i]!.text)) {
        items.push(lines[i]!.text.replace(OL_RE, ""));
        i++;
      }
      emit({ kind: "ol", items }, i < m - 1, i);
      continue;
    }

    const para: string[] = [];
    while (i < m && !isBlockStart(lines, i)) {
      para.push(lines[i]!.text);
      i++;
    }
    if (para.length === 0) {
      para.push(line);
      i++;
    }
    emit({ kind: "p", lines: para }, i < m - 1, i);
  }

  const frozen = addedFrozen ? [...baseFrozen, ...addedFrozen] : baseFrozen;
  return { frozenEnd, frozen, open };
}

const STATIC_CACHE_MAX = 256;
const staticCache = new Map<string, RunMdParseState>();
const EMPTY_BLOCKS: RunMdBlock[] = [];

function parseRunMarkdownIncremental(prev: RunMdParseState | null, text: string): RunMdParseState {
  if (prev && prev.raw === text) return prev;
  if (!prev) {
    const hit = staticCache.get(text);
    if (hit) return hit;
  }

  const canReuse =
    prev !== null &&
    prev.frozenEnd > 0 &&
    text.length >= prev.frozenEnd &&
    text.charCodeAt(prev.frozenEnd - 1) === prev.frozenPrefix.charCodeAt(prev.frozenEnd - 1) &&
    text.charCodeAt(0) === prev.frozenPrefix.charCodeAt(0) &&
    text.startsWith(prev.frozenPrefix);

  if (!canReuse && prev) {
    const hit = staticCache.get(text);
    if (hit) return hit;
  }

  const from = canReuse ? prev.frozenEnd : 0;
  const baseFrozen = canReuse ? prev.frozen : EMPTY_BLOCKS;
  const { frozenEnd, frozen, open } = parseRunTail(text, from, baseFrozen);
  const frozenPrefix =
    canReuse && frozenEnd === prev.frozenEnd
      ? prev.frozenPrefix
      : frozenEnd > 0
        ? text.slice(0, frozenEnd)
        : "";
  const blocks = open.length === 0 ? frozen : frozen.length === 0 ? open : [...frozen, ...open];
  const state: RunMdParseState = { raw: text, frozenEnd, frozenPrefix, frozen, open, blocks };

  if (!prev && text.length > 0) {
    if (staticCache.size >= STATIC_CACHE_MAX) {
      const oldest = staticCache.keys().next().value;
      if (oldest !== undefined) staticCache.delete(oldest);
    }
    staticCache.set(text, state);
  }
  return state;
}

const RunMdBlockView = memo(function RunMdBlockView({
  block,
  blockIndex,
}: {
  block: RunMdBlock;
  blockIndex: number;
}) {
  const key = blockIndex + 1;
  switch (block.kind) {
    case "code":
      return (
        <div className="run-md-codeblock">
          <div className="run-md-codehead mono small muted">{block.lang || "code"}</div>
          <pre className="run-md-pre">
            <code>
              <Rich text={block.code} />
            </code>
          </pre>
        </div>
      );
    case "hr":
      return <hr className="run-md-hr" />;
    case "heading":
      return (
        <div
          className={`run-md-heading run-md-h${block.level}`}
          role="heading"
          aria-level={block.level}
        >
          {renderInline(block.text, `h${key}`)}
        </div>
      );
    case "quote":
      return (
        <blockquote className="run-md-quote">
          {block.lines.map((quoteLine, idx) => (
            <Fragment key={idx}>
              {idx > 0 && <br />}
              {renderInline(quoteLine, `q${key}-${idx}`)}
            </Fragment>
          ))}
        </blockquote>
      );
    case "table":
      return (
        <div className="run-md-table-wrap">
          <table className="run-md-table">
            <thead>
              <tr>
                {block.headers.map((header, hi) => (
                  <th key={hi}>{renderInline(header, `th${key}-${hi}`)}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {block.rows.map((row, ri) => (
                <tr key={ri}>
                  {block.headers.map((_, ci) => (
                    <td key={ci}>{renderInline(row[ci] ?? "", `td${key}-${ri}-${ci}`)}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    case "ul":
      return (
        <ul className="run-md-list">
          {block.items.map((item, idx) => (
            <li key={idx}>{renderInline(item, `ul${key}-${idx}`)}</li>
          ))}
        </ul>
      );
    case "ol":
      return (
        <ol className="run-md-list">
          {block.items.map((item, idx) => (
            <li key={idx}>{renderInline(item, `ol${key}-${idx}`)}</li>
          ))}
        </ol>
      );
    case "p":
      return (
        <p className="run-md-p">
          {block.lines.map((paraLine, idx) => (
            <Fragment key={idx}>
              {idx > 0 && <br />}
              {renderInline(paraLine, `p${key}-${idx}`)}
            </Fragment>
          ))}
        </p>
      );
  }
});

export const RunMarkdown = memo(function RunMarkdown({ text }: { text: string }) {
  const parseRef = useRef<RunMdParseState | null>(null);
  const parsed = useMemo(() => {
    if (!text.trim()) return null;
    const next = parseRunMarkdownIncremental(parseRef.current, text);
    parseRef.current = next;
    return next;
  }, [text]);

  if (!parsed) return null;
  return (
    <div className="run-md">
      {parsed.blocks.map((block, idx) => (
        <RunMdBlockView key={idx} block={block} blockIndex={idx} />
      ))}
    </div>
  );
});

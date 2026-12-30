export type MdBlock =
  | { kind: "code"; lang: string; code: string }
  | { kind: "hr" }
  | { kind: "heading"; text: string }
  | { kind: "quote"; lines: string[] }
  | { kind: "table"; headers: string[]; rows: string[][] }
  | { kind: "ul"; items: string[] }
  | { kind: "ol"; start: number; items: string[] }
  | { kind: "p"; lines: string[] };

export interface MarkdownParseState {
  raw: string;
  frozenEnd: number;
  frozenPrefix: string;
  frozen: MdBlock[];
  open: MdBlock[];
  blocks: MdBlock[];
}

interface ScannedLine {
  text: string;
  start: number;
}

const HR_RE = /^\s*(?:---+|===+|\*\*\*+)\s*$/;
const HEADING_RE = /^(#{1,4})\s+(.+)$/;
const HEADING_START_RE = /^#{1,4}\s+/;
const QUOTE_RE = /^\s*>\s?/;
const UL_RE = /^\s*[-*]\s+/;
const OL_RE = /^\s*\d+\.\s+/;
const SEP_CELL_RE = /^:?-{2,}:?$/;

export function splitTableRow(line: string): string[] {
  return line.trim().replace(/^\|/, "").replace(/\|$/, "").split("|").map((c) => c.trim());
}

export function isTableSeparator(line: string): boolean {
  const cells = splitTableRow(line);
  return cells.length > 0 && cells.every((c) => SEP_CELL_RE.test(c));
}

/**
 * Scan lines starting at `from` with exact `\r\n` -> `\n` semantics matching
 * `text.replace(/\r\n/g, "\n").split("\n")`.
 * Runs once per render on only the unfrozen tail (1-2 blocks during streaming).
 */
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

function parseTail(
  text: string,
  from: number,
  baseFrozen: MdBlock[],
): { frozenEnd: number; frozen: MdBlock[]; open: MdBlock[] } {
  const lines = scanLines(text, from);
  const m = lines.length;
  let frozenEnd = from;
  let addedFrozen: MdBlock[] | null = null;
  const open: MdBlock[] = [];
  let freezing = true;
  let i = 0;

  const emit = (block: MdBlock, closed: boolean, nextIndex: number) => {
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
    const trimmedStart = line.trimStart();

    if (trimmedStart.startsWith("```")) {
      const lang = trimmedStart.slice(3).trim();
      const codeLines: string[] = [];
      i++;
      while (i < m && !lines[i]!.text.trimStart().startsWith("```")) {
        codeLines.push(lines[i]!.text);
        i++;
      }
      const closedFence = i < m;
      if (closedFence) i++;
      // Closed once the closing fence itself is followed by a newline.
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
    if (heading?.[2]) {
      i++;
      emit({ kind: "heading", text: heading[2] }, i <= m - 1, i);
      continue;
    }

    if (QUOTE_RE.test(line)) {
      const qLines: string[] = [];
      while (i < m && QUOTE_RE.test(lines[i]!.text)) {
        qLines.push(lines[i]!.text.replace(QUOTE_RE, ""));
        i++;
      }
      // Closed once a complete non-quote line terminates the quote.
      emit({ kind: "quote", lines: qLines }, i < m - 1, i);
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
      const start = Math.max(1, Number.parseInt(line.trim(), 10) || 1);
      while (i < m && OL_RE.test(lines[i]!.text)) {
        items.push(lines[i]!.text.replace(OL_RE, ""));
        i++;
      }
      emit({ kind: "ol", start, items }, i < m - 1, i);
      continue;
    }

    // Always consume this line. A partial block opener such as "## " alone would otherwise loop forever.
    const para: string[] = [line];
    i++;
    while (i < m) {
      const next = lines[i]!.text;
      if (
        !next.trim() ||
        next.trimStart().startsWith("```") ||
        HEADING_START_RE.test(next) ||
        QUOTE_RE.test(next) ||
        UL_RE.test(next) ||
        OL_RE.test(next) ||
        HR_RE.test(next)
      ) {
        break;
      }
      para.push(next);
      i++;
    }
    // Closed once the terminating line is complete, which also fixes any table lookahead on line + 1.
    emit({ kind: "p", lines: para }, i < m - 1, i);
  }

  const frozen = addedFrozen ? [...baseFrozen, ...addedFrozen] : baseFrozen;
  return { frozenEnd, frozen, open };
}

const STATIC_CACHE_MAX = 256;
const staticCache = new Map<string, MarkdownParseState>();
const EMPTY_BLOCKS: MdBlock[] = [];

/**
 * Parse markdown into blocks, reusing finished blocks when `text` grows by appending.
 * Pure: never mutates `prev`.
 */
export function parseMarkdownIncremental(
  prev: MarkdownParseState | null,
  text: string,
): MarkdownParseState {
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
  const { frozenEnd, frozen, open } = parseTail(text, from, baseFrozen);
  const frozenPrefix =
    canReuse && frozenEnd === prev.frozenEnd
      ? prev.frozenPrefix
      : frozenEnd > 0
        ? text.slice(0, frozenEnd)
        : "";
  const blocks = open.length === 0 ? frozen : frozen.length === 0 ? open : [...frozen, ...open];
  const state: MarkdownParseState = { raw: text, frozenEnd, frozenPrefix, frozen, open, blocks };

  if (!prev && text.length > 0) {
    if (staticCache.size >= STATIC_CACHE_MAX) {
      const oldest = staticCache.keys().next().value;
      if (oldest !== undefined) staticCache.delete(oldest);
    }
    staticCache.set(text, state);
  }

  return state;
}

/** One-shot parse without caching, used for reference equivalence tests. */
export function parseMarkdownOneShot(text: string): MdBlock[] {
  const { frozen, open } = parseTail(text, 0, EMPTY_BLOCKS);
  return open.length === 0 ? frozen : frozen.length === 0 ? open : [...frozen, ...open];
}

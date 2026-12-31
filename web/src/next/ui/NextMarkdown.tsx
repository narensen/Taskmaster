import { Fragment, memo, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Check, Copy } from "lucide-react";
import type { ThemedToken } from "../../files/highlight";
import { openLinkedFile } from "../../fileLinks";
import { go } from "../store/router";
import { parseMarkdownIncremental, type MarkdownParseState, type MdBlock } from "./nextMarkdownBlocks";

function decodeFileLabel(href: string): string {
  try {
    return decodeURIComponent(href.replace(/^file:\/\//, ""));
  } catch {
    return href.replace(/^file:\/\//, "");
  }
}

function isWebUrl(raw: string): boolean {
  return /^https?:\/\//i.test(raw) || /^www\.[a-z0-9-]+(\.[a-z0-9-]+)+/i.test(raw);
}

function normalizeWebUrl(raw: string): string {
  return /^https?:\/\//i.test(raw) ? raw : `https://${raw}`;
}

function isLocalLinkTarget(raw: string): boolean {
  const s = raw.trim();
  if (!s || /\s/.test(s) || s.length > 2048) return false;
  const m = /^([a-z][a-z0-9+.-]*):(.*)$/i.exec(s);
  if (!m) return true;
  const scheme = m[1]!.toLowerCase();
  const rest = m[2]!;
  if (scheme === "file") return true;
  return /\.[a-z0-9]{1,12}$/.test(scheme) && /^\d+(?::\d+)?$/.test(rest);
}

function looksLikeFilePath(raw: string): boolean {
  const s = raw.trim();
  if (!s || /\s/.test(s) || s.length > 320) return false;
  if (s.startsWith("file://") || /^~\/[^\s]+/.test(s)) return true;
  if (/^\/(?:home|Users|tmp|var|opt|etc|mnt|media|srv|usr|Volumes)\/[^\s]+/.test(s)) return true;
  return /^(?:\.{1,2}\/)?[A-Za-z0-9_.-]+(?:\/[A-Za-z0-9_.@+-]+)+\.[A-Za-z0-9]{1,8}(?::\d+(?::\d+)?|#L\d+(?:-L?\d+)?)?$/.test(s);
}

/** The names people put on a block of code, as the ending the colours go by. */
const ENDING: Record<string, string> = { typescript: "ts", javascript: "js", python: "py", rust: "rs", golang: "go", markdown: "md", shell: "sh", console: "sh", shellscript: "sh", "shell-session": "sh", patch: "diff" };
const COLOURED = /^(?:[mc]?[tj]s|[tj]sx|jsonc?|css|html?|md|rs|toml|ya?ml|sh|bash|zsh|py|go)$/;
const COLOUR_MAX = 30_000;

/** Colours come once the words stand still: open blocks (few) × pauses, never × words. */
function useColours(lang: string, code: string): ThemedToken[][] | null {
  const [had, setHad] = useState<{ code: string; tokens: ThemedToken[][] } | null>(null);
  useEffect(() => {
    const word = lang.trim().toLowerCase().split(/[\s:,{]/)[0] ?? "";
    const ending = ENDING[word] ?? word;
    if (!COLOURED.test(ending) || code.length > COLOUR_MAX) return;
    let live = true;
    const timer = window.setTimeout(() => {
      void import("../../files/highlight").then((m) => m.tokenize(code, `x.${ending}`)).then((tokens) => { if (live && tokens) setHad({ code, tokens }); }, () => undefined);
    }, 140);
    return () => { live = false; window.clearTimeout(timer); };
  }, [lang, code]);
  return had?.code === code ? had.tokens : null;
}

const CodeBlock = memo(function CodeBlock({ lang, code }: { lang: string; code: string }) {
  const [copied, setCopied] = useState(false);
  const tokens = useColours(lang, code);
  const timer = useRef<number | null>(null);
  useEffect(() => () => { if (timer.current !== null) window.clearTimeout(timer.current); }, []);

  const copy = () => {
    void navigator.clipboard?.writeText(code).then(() => {
      setCopied(true);
      if (timer.current !== null) window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => setCopied(false), 1600);
    });
  };

  return (
    <div className="tm-md-code">
      <div className="tm-md-code-head">
        <span className="tm-mono">{lang.trim() || "text"}</span>
        <button type="button" className="tm-btn-text" onClick={copy}>
          {copied ? <Check size={12} aria-hidden /> : <Copy size={12} aria-hidden />}
          <span>{copied ? "Copied" : "Copy"}</span>
        </button>
      </div>
      <pre className="tm-md-pre tm-mono"><code>{tokens ? tokens.map((line, i) => <Fragment key={i}>{i > 0 && "\n"}{line.map((t, j) => <span key={j} style={t.color ? { color: t.color } : undefined}>{t.content}</span>)}</Fragment>) : code}</code></pre>
    </div>
  );
});

/** Pages of Taskmaster itself: a coding thread, or a chat with a bot. */
const OWN_PAGE = /^\/(?:code\/[\w-]+|\?bot=)/;

const INLINE_HINT_RE = /[*~`[:/]/;
const INLINE_SOURCE =
  "(!\\[([^\\]\\n]*)\\]\\(((?:https?:\\/\\/|data:image\\/)[^\\s)]+)\\)|\\*\\*([^*\\n]+?)\\*\\*|\\*([^*\\n]+?)\\*|~~([^~\\n]+?)~~|`([^`\\n]+?)`|\\[([^\\]\\n]+)\\]\\(([^\\s)]+)\\)|((?:https?:\\/\\/|file:\\/\\/\\/|www\\.)[^\\s<>()]+)|((?:~\\/|\\/(?:home|Users|tmp|var|opt|etc|mnt|media|srv|usr|Volumes)\\/)[^\\s<>()'\"`]+))";
const INLINE_RE_POOL: RegExp[] = [];

function inlineRegexAt(depth: number): RegExp {
  let re = INLINE_RE_POOL[depth];
  if (!re) {
    re = new RegExp(INLINE_SOURCE, "g");
    INLINE_RE_POOL[depth] = re;
  }
  re.lastIndex = 0;
  return re;
}

const INLINE_CACHE_MAX = 512;
const inlineCache = new Map<string, ReactNode[]>();

function renderInline(text: string, depth = 0, cacheable = true): ReactNode[] {
  if (!text) return [];
  if (!INLINE_HINT_RE.test(text) && !text.includes("www.")) return [text];
  if (depth === 0 && text.length <= 2048) {
    const cached = inlineCache.get(text);
    if (cached) {
      if (cacheable) {
        inlineCache.delete(text);
        inlineCache.set(text, cached);
      }
      return cached;
    }
  }
  const nodes: ReactNode[] = [];
  const pattern = inlineRegexAt(depth);
  let last = 0;
  let key = 0;
  let match: RegExpExecArray | null;

  while ((match = pattern.exec(text)) !== null) {
    if (match.index > last) nodes.push(text.slice(last, match.index));
    if (match[2] !== undefined && match[3] !== undefined) {
      nodes.push(<img key={key++} src={match[3]} alt={match[2] || "Image"} className="tm-md-img" loading="lazy" />);
    } else if (match[4] !== undefined) {
      nodes.push(<strong key={key++}>{renderInline(match[4], depth + 1, cacheable)}</strong>);
    } else if (match[5] !== undefined) {
      nodes.push(<em key={key++}>{match[5]}</em>);
    } else if (match[6] !== undefined) {
      nodes.push(<del key={key++}>{match[6]}</del>);
    } else if (match[7] !== undefined) {
      const code = match[7];
      if (isWebUrl(code)) {
        nodes.push(
          <a key={key++} href={normalizeWebUrl(code)} target="_blank" rel="noreferrer" className="tm-md-link">
            <code className="tm-mono">{code}</code>
          </a>,
        );
      } else if (looksLikeFilePath(code)) {
        nodes.push(
          <a
            key={key++}
            href={code}
            className="tm-md-link"
            onClick={(e) => {
              e.preventDefault();
              openLinkedFile(code);
            }}
          >
            <code className="tm-mono">{code}</code>
          </a>,
        );
      } else {
        nodes.push(<code key={key++} className="tm-md-inline-code tm-mono">{code}</code>);
      }
    } else if (match[8] !== undefined && match[9] !== undefined) {
      const href = match[9];
      if (isWebUrl(href)) {
        nodes.push(
          <a key={key++} href={normalizeWebUrl(href)} target="_blank" rel="noreferrer" className="tm-md-link">
            {match[8]}
          </a>,
        );
      } else if (isLocalLinkTarget(href)) {
        nodes.push(
          <a
            key={key++}
            href={href}
            className="tm-md-link"
            onClick={(e) => {
              e.preventDefault();
              if (OWN_PAGE.test(href)) go(href);
              else openLinkedFile(href);
            }}
          >
            {match[8]}
          </a>,
        );
      } else {
        nodes.push(match[8]);
      }
    } else if (match[10] !== undefined) {
      const cleaned = match[10].replace(/[.,;:!?)]+$/, "");
      const tail = match[10].slice(cleaned.length);
      if (cleaned.startsWith("file://")) {
        nodes.push(
          <a
            key={key++}
            href={cleaned}
            className="tm-md-link"
            onClick={(e) => {
              e.preventDefault();
              openLinkedFile(cleaned);
            }}
          >
            {decodeFileLabel(cleaned)}
          </a>,
        );
      } else {
        nodes.push(
          <a key={key++} href={normalizeWebUrl(cleaned)} target="_blank" rel="noreferrer" className="tm-md-link">
            {cleaned}
          </a>,
        );
      }
      if (tail) nodes.push(tail);
    } else if (match[11] !== undefined) {
      const cleaned = match[11].replace(/[.,;:!?)]+$/, "");
      const tail = match[11].slice(cleaned.length);
      nodes.push(
        <a
          key={key++}
          href={cleaned}
          className="tm-md-link"
          onClick={(e) => {
            e.preventDefault();
            openLinkedFile(cleaned);
          }}
        >
          {cleaned}
        </a>,
      );
      if (tail) nodes.push(tail);
    }
    last = match.index + match[0].length;
  }

  if (last < text.length) nodes.push(text.slice(last));
  if (cacheable && depth === 0 && text.length <= 2048) {
    if (inlineCache.size >= INLINE_CACHE_MAX) {
      const oldest = inlineCache.keys().next().value;
      if (oldest !== undefined) inlineCache.delete(oldest);
    }
    inlineCache.set(text, nodes);
  }
  return nodes;
}

const ListItemView = memo(function ListItemView({ text, cacheable }: { text: string; cacheable: boolean }) {
  return <li>{renderInline(text, 0, cacheable)}</li>;
});

function sameStringList(a: readonly string[], b: readonly string[]): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

const TableHeadRow = memo(
  function TableHeadRow({ headers, cacheable }: { headers: string[]; cacheable: boolean }) {
    return (
      <tr>
        {headers.map((h, hi) => (
          <th key={hi}>{renderInline(h, 0, cacheable)}</th>
        ))}
      </tr>
    );
  },
  (prev, next) => prev.cacheable === next.cacheable && sameStringList(prev.headers, next.headers),
);

const TableRowView = memo(
  function TableRowView({ row, cols, cacheable }: { row: string[]; cols: number; cacheable: boolean }) {
    return (
      <tr>
        {Array.from({ length: cols }, (_, ci) => (
          <td key={ci}>{renderInline(row[ci] ?? "", 0, cacheable)}</td>
        ))}
      </tr>
    );
  },
  (prev, next) => prev.cols === next.cols && prev.cacheable === next.cacheable && sameStringList(prev.row, next.row),
);

/** One memoised markdown block so streamed updates only reconcile the open tail. */
const MarkdownBlockView = memo(function MarkdownBlockView({ block, cacheable }: { block: MdBlock; cacheable: boolean }) {
  switch (block.kind) {
    case "code":
      return <CodeBlock lang={block.lang} code={block.code} />;
    case "hr":
      return <hr className="tm-md-hr" />;
    case "heading":
      return <div className="tm-md-heading">{renderInline(block.text, 0, cacheable)}</div>;
    case "quote":
      return (
        <blockquote className="tm-md-quote">
          {block.lines.map((q, idx) => (
            <Fragment key={idx}>{idx > 0 && <br />}{renderInline(q, 0, cacheable || idx < block.lines.length - 1)}</Fragment>
          ))}
        </blockquote>
      );
    case "table":
      return (
        <div className="tm-md-table-wrap">
          <table className="tm-md-table">
            <thead>
              <TableHeadRow headers={block.headers} cacheable={cacheable || block.rows.length > 0} />
            </thead>
            <tbody>
              {block.rows.map((r, ri) => (
                <TableRowView
                  key={ri}
                  row={r}
                  cols={block.headers.length}
                  cacheable={cacheable || ri < block.rows.length - 1}
                />
              ))}
            </tbody>
          </table>
        </div>
      );
    case "ul":
      return (
        <ul className="tm-md-list">
          {block.items.map((item, idx) => (
            <ListItemView key={idx} text={item} cacheable={cacheable || idx < block.items.length - 1} />
          ))}
        </ul>
      );
    case "ol":
      return (
        <ol className="tm-md-list" start={block.start === 1 ? undefined : block.start}>
          {block.items.map((item, idx) => (
            <ListItemView key={idx} text={item} cacheable={cacheable || idx < block.items.length - 1} />
          ))}
        </ol>
      );
    case "p":
      return (
        <p className="tm-md-p">
          {block.lines.map((p, idx) => (
            <Fragment key={idx}>{idx > 0 && <br />}{renderInline(p, 0, cacheable || idx < block.lines.length - 1)}</Fragment>
          ))}
        </p>
      );
  }
});

export function NextMarkdownBlocks({ blocks, frozenCount }: { blocks: MdBlock[]; frozenCount?: number }) {
  const limit = frozenCount ?? blocks.length;
  return (
    <div className="tm-md">
      {blocks.map((block, idx) => (
        <MarkdownBlockView key={idx} block={block} cacheable={idx < limit} />
      ))}
    </div>
  );
}

export const NextMarkdown = memo(function NextMarkdown({ text }: { text: string }) {
  // Streamed replies update up to 60x/s for 1 active turn; finished blocks stay memoised.
  const stateRef = useRef<MarkdownParseState | null>(null);
  const parsed = useMemo(() => {
    const next = parseMarkdownIncremental(stateRef.current, text);
    stateRef.current = next;
    return next;
  }, [text]);

  // One list, so a block that finishes stays the same element and keeps its scroll and selection.
  return <NextMarkdownBlocks blocks={parsed.blocks} frozenCount={parsed.frozen.length} />;
});

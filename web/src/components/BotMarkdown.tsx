import { Fragment, memo, useDeferredValue, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Check, Copy, Eye } from "lucide-react";
import { openLinkedFile as openLocalFile } from "../fileLinks";
import type { ThemedToken } from "../files/highlight";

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

/** Reject active schemes in Markdown links; only web and local file targets become links. */
function isLocalLinkTarget(raw: string): boolean {
  const s = raw.trim();
  if (!s || /\s/.test(s) || s.length > 2048) return false;
  const match = /^([a-z][a-z0-9+.-]*):(.*)$/i.exec(s);
  if (!match) return true;
  const scheme = match[1]!.toLowerCase();
  const rest = match[2]!;
  if (scheme === "file") return true;
  // A workspace filename with a line suffix (README.md:1) is a path, not a URI scheme.
  return /\.[a-z0-9]{1,12}$/.test(scheme) && /^\d+(?::\d+)?$/.test(rest);
}

/** True when a backticked or markdown-linked target looks like a reachable local or indexed file path. */
function looksLikeFilePath(raw: string): boolean {
  const s = raw.trim();
  if (!s || /\s/.test(s) || s.length > 320) return false;
  if (s.startsWith("file://")) return true;
  if (/^~\/[^\s]+/.test(s)) return true;
  if (/^\/(?:home|Users|tmp|var|opt|etc|mnt|media|srv|usr|Volumes)\/[^\s]+/.test(s)) return true;
  // Indexed workspace-relative file path with a known extension (optional :line[:col] or #L10[-L20]).
  if (
    /^(?:\.{1,2}\/)?[A-Za-z0-9_.-]+(?:\/[A-Za-z0-9_.@+-]+)+\.[A-Za-z0-9]{1,8}(?::\d+(?::\d+)?|#L\d+(?:-L?\d+)?)?$/.test(
      s,
    )
  ) {
    return true;
  }
  return false;
}

const LANG_EXT: Record<string, string> = {
  ts: "x.ts",
  typescript: "x.ts",
  tsx: "x.tsx",
  js: "x.js",
  javascript: "x.js",
  jsx: "x.jsx",
  json: "x.json",
  jsonc: "x.json",
  css: "x.css",
  html: "x.html",
  htm: "x.html",
  md: "x.md",
  markdown: "x.md",
  rs: "x.rs",
  rust: "x.rs",
  toml: "x.toml",
  yaml: "x.yaml",
  yml: "x.yaml",
  sh: "x.sh",
  bash: "x.sh",
  zsh: "x.sh",
  shell: "x.sh",
  py: "x.py",
  python: "x.py",
  go: "x.go",
};

const CodeBlock = memo(function CodeBlock({
  lang,
  code,
  streaming,
}: {
  lang: string;
  code: string;
  streaming?: boolean;
}) {
  const [tokens, setTokens] = useState<ThemedToken[][] | null>(null);
  const [copyState, setCopyState] = useState<"idle" | "copied" | "failed">("idle");
  const normLang = lang.trim().toLowerCase();
  const canPreview = normLang === "svg" || normLang === "html";
  const [showPreview, setShowPreview] = useState(normLang === "svg");
  const previewPicked = useRef(false);
  const copyTimer = useRef<number | null>(null);

  useEffect(() => {
    if (!previewPicked.current) setShowPreview(normLang === "svg");
  }, [normLang]);

  useEffect(() => () => {
    if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
  }, []);

  useEffect(() => {
    if (streaming) {
      setTokens(null);
      return;
    }
    let alive = true;
    const fakePath = LANG_EXT[normLang];
    if (!fakePath) {
      setTokens(null);
      return;
    }
    // Wait for a streamed fence to settle, and load Shiki only when code actually renders.
    const timer = window.setTimeout(() => {
      void import("../files/highlight")
        .then(({ languageOf, tokenize }) => (languageOf(fakePath) ? tokenize(code, fakePath) : null))
        .then((res) => {
          if (!alive) return;
          if (res) setTokens(res);
          else setTokens(null);
        })
        .catch(() => {});
    }, 100);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [code, normLang, streaming]);

  const copyCode = () => {
    const fail = () => {
      setCopyState("failed");
      if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => setCopyState("idle"), 1600);
    };
    if (!navigator.clipboard?.writeText) {
      fail();
      return;
    }
    void navigator.clipboard.writeText(code).then(() => {
      setCopyState("copied");
      if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => setCopyState("idle"), 1600);
    }).catch(fail);
  };

  const previewHtml =
    normLang === "svg"
      ? `<!doctype html><html><body style="margin:0;display:flex;align-items:center;justify-content:center;min-height:100vh;background:transparent">${code}</body></html>`
      : code;

  return (
    <div className="comp-md-codewrap">
      <div className="comp-md-codehead mono small">
        <span className="muted">{normLang || "code"}</span>
        <div className="row gap small">
          {canPreview && (
            <button
              type="button"
              className="comp-md-codebtn"
              aria-pressed={showPreview}
              onClick={() => {
                previewPicked.current = true;
                setShowPreview((v) => !v);
              }}
              title={showPreview ? "Hide live preview" : "Preview inline"}
            >
              <Eye size={11} aria-hidden /> {showPreview ? "Hide preview" : "Preview"}
            </button>
          )}
          <button
            type="button"
            className="comp-md-codebtn"
            onClick={copyCode}
            title="Copy snippet"
          >
            {copyState === "copied" ? <Check size={11} aria-hidden /> : <Copy size={11} aria-hidden />}{" "}
            {copyState === "copied" ? "Copied" : copyState === "failed" ? "Copy failed" : "Copy"}
          </button>
        </div>
      </div>

      {showPreview && canPreview && (
        <div className="comp-md-svg-stage">
          <iframe
            title={`${normLang} preview`}
            sandbox="allow-scripts"
            referrerPolicy="no-referrer"
            srcDoc={previewHtml}
            className="comp-md-svg-frame"
          />
        </div>
      )}

      <pre className="comp-md-pre mono">
        <code>
          {tokens
            ? tokens.map((lineTokens, li) => (
                <span key={li} className="comp-md-codeline">
                  {lineTokens.map((tk, ti) => (
                    <span key={ti} style={{ color: tk.color }}>
                      {tk.content}
                    </span>
                  ))}
                  {li < tokens.length - 1 ? "\n" : ""}
                </span>
              ))
            : code}
        </code>
      </pre>
    </div>
  );
});

/** Render inline Markdown (**bold**, *italic*, ~~strike~~, `code`, ![img](url), [label](url|path), bare URLs, and file paths)
 * safely as React elements with zero dangerouslySetInnerHTML. */
function renderInline(text: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  const pattern =
    /(!\[([^\]\n]*)\]\(((?:https?:\/\/|data:image\/)[^\s)]+)\)|\*\*([^*\n]+?)\*\*|\*([^*\n]+?)\*|~~([^~\n]+?)~~|`([^`\n]+?)`|\[([^\]\n]+)\]\(([^\s)]+)\)|((?:https?:\/\/|file:\/\/\/|www\.)[^\s<>()]+)|((?:~\/|\/(?:home|Users|tmp|var|opt|etc|mnt|media|srv|Volumes)\/)[^\s<>()'"`]+))/g;
  let last = 0;
  let key = 0;
  let match: RegExpExecArray | null;

  while ((match = pattern.exec(text)) !== null) {
    if (match.index > last) {
      nodes.push(text.slice(last, match.index));
    }
    if (match[2] !== undefined && match[3] !== undefined) {
      nodes.push(
        <img
          key={key++}
          src={match[3]}
          alt={match[2] || "Embedded image"}
          className="comp-md-img"
          loading="lazy"
        />,
      );
    } else if (match[4] !== undefined) {
      nodes.push(<strong key={key++}>{renderInline(match[4])}</strong>);
    } else if (match[5] !== undefined) {
      nodes.push(<em key={key++}>{match[5]}</em>);
    } else if (match[6] !== undefined) {
      nodes.push(<del key={key++}>{match[6]}</del>);
    } else if (match[7] !== undefined) {
      const codeText = match[7];
      if (isWebUrl(codeText)) {
        const href = normalizeWebUrl(codeText);
        nodes.push(
          <a key={key++} href={href} target="_blank" rel="noreferrer" className="comp-file-link">
            <code className="mono">{codeText}</code>
          </a>,
        );
      } else if (looksLikeFilePath(codeText)) {
        nodes.push(
          <a
            key={key++}
            href={codeText}
            className="comp-file-link"
            title={`Open ${decodeFileLabel(codeText)}`}
            onClick={(e) => {
              e.preventDefault();
              openLocalFile(codeText);
            }}
          >
            <code className="mono">{codeText}</code>
          </a>,
        );
      } else {
        nodes.push(
          <code key={key++} className="mono">
            {codeText}
          </code>,
        );
      }
    } else if (match[8] !== undefined && match[9] !== undefined) {
      const href = match[9];
      if (isWebUrl(href)) {
        nodes.push(
          <a key={key++} href={normalizeWebUrl(href)} target="_blank" rel="noreferrer">
            {match[8]}
          </a>,
        );
      } else if (isLocalLinkTarget(href)) {
        nodes.push(
          <a
            key={key++}
            href={href}
            className="comp-file-link"
            title={`Open ${decodeFileLabel(href)}`}
            onClick={(e) => {
              e.preventDefault();
              openLocalFile(href);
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
      const trailing = match[10].slice(cleaned.length);
      if (cleaned.startsWith("file://")) {
        nodes.push(
          <a
            key={key++}
            href={cleaned}
            className="comp-file-link"
            title={`Open ${decodeFileLabel(cleaned)}`}
            onClick={(e) => {
              e.preventDefault();
              openLocalFile(cleaned);
            }}
          >
            {decodeFileLabel(cleaned)}
          </a>,
        );
      } else {
        nodes.push(
          <a key={key++} href={normalizeWebUrl(cleaned)} target="_blank" rel="noreferrer">
            {cleaned}
          </a>,
        );
      }
      if (trailing) nodes.push(trailing);
    } else if (match[11] !== undefined) {
      const cleaned = match[11].replace(/[.,;:!?)]+$/, "");
      const trailing = match[11].slice(cleaned.length);
      nodes.push(
        <a
          key={key++}
          href={cleaned}
          className="comp-file-link"
          title={`Open ${cleaned}`}
          onClick={(e) => {
            e.preventDefault();
            openLocalFile(cleaned);
          }}
        >
          {cleaned}
        </a>,
      );
      if (trailing) nodes.push(trailing);
    }
    last = match.index + match[0].length;
  }

  if (last < text.length) {
    nodes.push(text.slice(last));
  }
  return nodes;
}

type BotMdBlock =
  | { kind: "code"; lang: string; code: string; closed: boolean }
  | { kind: "hr" }
  | { kind: "heading"; text: string }
  | { kind: "quote"; lines: string[] }
  | { kind: "table"; headers: string[]; rows: string[][] }
  | { kind: "ul"; items: string[] }
  | { kind: "ol"; start: number; items: string[] }
  | { kind: "p"; lines: string[] };

interface BotMdParseState {
  raw: string;
  frozenEnd: number;
  frozenPrefix: string;
  frozen: BotMdBlock[];
  open: BotMdBlock[];
  blocks: BotMdBlock[];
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

function splitTableRow(line: string): string[] {
  const trimmed = line.trim().replace(/^\|/, "").replace(/\|$/, "");
  return trimmed.split("|").map((c) => c.trim());
}

function isTableSeparator(line: string): boolean {
  const cells = splitTableRow(line);
  return cells.length > 0 && cells.every((c) => SEP_CELL_RE.test(c));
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

function parseBotTail(
  text: string,
  from: number,
  baseFrozen: BotMdBlock[],
): { frozenEnd: number; frozen: BotMdBlock[]; open: BotMdBlock[] } {
  const lines = scanLines(text, from);
  const m = lines.length;
  let frozenEnd = from;
  let addedFrozen: BotMdBlock[] | null = null;
  const open: BotMdBlock[] = [];
  let freezing = true;
  let i = 0;

  const emit = (block: BotMdBlock, closed: boolean, nextIndex: number) => {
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
      emit(
        { kind: "code", lang, code: codeLines.join("\n"), closed: closedFence },
        closedFence && i <= m - 1,
        i,
      );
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
    emit({ kind: "p", lines: para }, i < m - 1, i);
  }

  const frozen = addedFrozen ? [...baseFrozen, ...addedFrozen] : baseFrozen;
  return { frozenEnd, frozen, open };
}

const STATIC_CACHE_MAX = 256;
const staticCache = new Map<string, BotMdParseState>();
const EMPTY_BLOCKS: BotMdBlock[] = [];

function parseBotMarkdownIncremental(prev: BotMdParseState | null, text: string): BotMdParseState {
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
  const { frozenEnd, frozen, open } = parseBotTail(text, from, baseFrozen);
  const frozenPrefix =
    canReuse && frozenEnd === prev.frozenEnd
      ? prev.frozenPrefix
      : frozenEnd > 0
        ? text.slice(0, frozenEnd)
        : "";
  const blocks = open.length === 0 ? frozen : frozen.length === 0 ? open : [...frozen, ...open];
  const state: BotMdParseState = { raw: text, frozenEnd, frozenPrefix, frozen, open, blocks };

  if (!prev && text.length > 0) {
    if (staticCache.size >= STATIC_CACHE_MAX) {
      const oldest = staticCache.keys().next().value;
      if (oldest !== undefined) staticCache.delete(oldest);
    }
    staticCache.set(text, state);
  }
  return state;
}

const BotMdBlockView = memo(function BotMdBlockView({ block }: { block: BotMdBlock }) {
  switch (block.kind) {
    case "code":
      return <CodeBlock lang={block.lang} code={block.code} streaming={!block.closed} />;
    case "hr":
      return <hr className="comp-md-hr" />;
    case "heading":
      return <div className="comp-md-heading">{renderInline(block.text)}</div>;
    case "quote":
      return (
        <blockquote className="comp-md-quote">
          {block.lines.map((qLine, idx) => (
            <Fragment key={idx}>
              {idx > 0 && <br />}
              {renderInline(qLine)}
            </Fragment>
          ))}
        </blockquote>
      );
    case "table":
      return (
        <div className="comp-md-table-wrap">
          <table className="comp-md-table">
            <thead>
              <tr>
                {block.headers.map((h, hi) => (
                  <th key={hi}>{renderInline(h)}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {block.rows.map((r, ri) => (
                <tr key={ri}>
                  {block.headers.map((_, ci) => (
                    <td key={ci}>{renderInline(r[ci] ?? "")}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    case "ul":
      return (
        <ul className="comp-md-list">
          {block.items.map((item, idx) => (
            <li key={idx}>{renderInline(item)}</li>
          ))}
        </ul>
      );
    case "ol":
      return (
        <ol className="comp-md-list" start={block.start === 1 ? undefined : block.start}>
          {block.items.map((item, idx) => (
            <li key={idx}>{renderInline(item)}</li>
          ))}
        </ol>
      );
    case "p":
      return (
        <p className="comp-md-p">
          {block.lines.map((pLine, idx) => (
            <Fragment key={idx}>
              {idx > 0 && <br />}
              {renderInline(pLine)}
            </Fragment>
          ))}
        </p>
      );
  }
});

export const BotMarkdown = memo(function BotMarkdown({ text }: { text: string }) {
  // Streamed replies update on every frame; let the browser finish urgent input and
  // scroll work before re-parsing the turn's Markdown.
  const deferred = useDeferredValue(text);
  const parseRef = useRef<BotMdParseState | null>(null);
  const parsed = useMemo(() => {
    const next = parseBotMarkdownIncremental(parseRef.current, deferred);
    parseRef.current = next;
    return next;
  }, [deferred]);

  return (
    <div className="comp-md">
      {parsed.blocks.map((block, idx) => (
        <BotMdBlockView key={idx} block={block} />
      ))}
    </div>
  );
});

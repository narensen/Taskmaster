import { Fragment, memo, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Check, Copy } from "lucide-react";
import { openLinkedFile } from "../../fileLinks";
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

const CodeBlock = memo(function CodeBlock({ lang, code }: { lang: string; code: string }) {
  const [copied, setCopied] = useState(false);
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
      <pre className="tm-md-pre tm-mono"><code>{code}</code></pre>
    </div>
  );
});

const INLINE_HINT_RE = /[*~`[:/]/;

function renderInline(text: string): ReactNode[] {
  if (!text) return [];
  if (!INLINE_HINT_RE.test(text) && !text.includes("www.")) return [text];
  const nodes: ReactNode[] = [];
  const pattern =
    /(!\[([^\]\n]*)\]\(((?:https?:\/\/|data:image\/)[^\s)]+)\)|\*\*([^*\n]+?)\*\*|\*([^*\n]+?)\*|~~([^~\n]+?)~~|`([^`\n]+?)`|\[([^\]\n]+)\]\(([^\s)]+)\)|((?:https?:\/\/|file:\/\/\/|www\.)[^\s<>()]+)|((?:~\/|\/(?:home|Users|tmp|var|opt|etc|mnt|media|srv|Volumes)\/)[^\s<>()'"`]+))/g;
  let last = 0;
  let key = 0;
  let match: RegExpExecArray | null;

  while ((match = pattern.exec(text)) !== null) {
    if (match.index > last) nodes.push(text.slice(last, match.index));
    if (match[2] !== undefined && match[3] !== undefined) {
      nodes.push(<img key={key++} src={match[3]} alt={match[2] || "Image"} className="tm-md-img" loading="lazy" />);
    } else if (match[4] !== undefined) {
      nodes.push(<strong key={key++}>{renderInline(match[4])}</strong>);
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
              openLinkedFile(href);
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
  return nodes;
}

/** One memoised markdown block so streamed updates only reconcile the open tail. */
const MarkdownBlockView = memo(function MarkdownBlockView({ block }: { block: MdBlock }) {
  switch (block.kind) {
    case "code":
      return <CodeBlock lang={block.lang} code={block.code} />;
    case "hr":
      return <hr className="tm-md-hr" />;
    case "heading":
      return <div className="tm-md-heading">{renderInline(block.text)}</div>;
    case "quote":
      return (
        <blockquote className="tm-md-quote">
          {block.lines.map((q, idx) => (
            <Fragment key={idx}>{idx > 0 && <br />}{renderInline(q)}</Fragment>
          ))}
        </blockquote>
      );
    case "table":
      return (
        <div className="tm-md-table-wrap">
          <table className="tm-md-table">
            <thead>
              <tr>{block.headers.map((h, hi) => <th key={hi}>{renderInline(h)}</th>)}</tr>
            </thead>
            <tbody>
              {block.rows.map((r, ri) => (
                <tr key={ri}>{block.headers.map((_, ci) => <td key={ci}>{renderInline(r[ci] ?? "")}</td>)}</tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    case "ul":
      return (
        <ul className="tm-md-list">
          {block.items.map((item, idx) => <li key={idx}>{renderInline(item)}</li>)}
        </ul>
      );
    case "ol":
      return (
        <ol className="tm-md-list" start={block.start === 1 ? undefined : block.start}>
          {block.items.map((item, idx) => <li key={idx}>{renderInline(item)}</li>)}
        </ol>
      );
    case "p":
      return (
        <p className="tm-md-p">
          {block.lines.map((p, idx) => <Fragment key={idx}>{idx > 0 && <br />}{renderInline(p)}</Fragment>)}
        </p>
      );
  }
});

const FrozenMarkdownBlocks = memo(function FrozenMarkdownBlocks({ blocks }: { blocks: MdBlock[] }) {
  return (
    <>
      {blocks.map((block, idx) => (
        <MarkdownBlockView key={idx} block={block} />
      ))}
    </>
  );
});

export function NextMarkdownBlocks({ blocks }: { blocks: MdBlock[] }) {
  return (
    <div className="tm-md">
      {blocks.map((block, idx) => (
        <MarkdownBlockView key={idx} block={block} />
      ))}
    </div>
  );
}

export const NextMarkdown = memo(function NextMarkdown({ text }: { text: string }) {
  // Streamed replies update up to 60x/s for 1 active turn; finished blocks stay memoised.
  const stateRef = useRef<MarkdownParseState | null>(null);
  const parsed = useMemo(() => parseMarkdownIncremental(stateRef.current, text), [text]);
  useEffect(() => {
    stateRef.current = parsed;
  }, [parsed]);

  const frozenCount = parsed.frozen.length;
  return (
    <div className="tm-md">
      {frozenCount > 0 && <FrozenMarkdownBlocks blocks={parsed.frozen} />}
      {parsed.open.map((block, idx) => (
        <MarkdownBlockView key={frozenCount + idx} block={block} />
      ))}
    </div>
  );
});

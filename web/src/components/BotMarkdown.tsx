import { Fragment, memo, useDeferredValue, useEffect, useRef, useState, type ReactNode } from "react";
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

function CodeBlock({ lang, code }: { lang: string; code: string }) {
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
  }, [code, normLang]);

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
}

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

function splitTableRow(line: string): string[] {
  const trimmed = line.trim().replace(/^\|/, "").replace(/\|$/, "");
  return trimmed.split("|").map((c) => c.trim());
}

function isTableSeparator(line: string): boolean {
  const cells = splitTableRow(line);
  return cells.length > 0 && cells.every((c) => /^:?-{2,}:?$/.test(c));
}

export const BotMarkdown = memo(function BotMarkdown({ text }: { text: string }) {
  // Streamed replies update on every frame; let the browser finish urgent input and
  // scroll work before re-parsing the turn's Markdown.
  const deferred = useDeferredValue(text);
  const lines = deferred.replace(/\r\n/g, "\n").split("\n");
  const blocks: ReactNode[] = [];
  let i = 0;
  let key = 0;

  while (i < lines.length) {
    const line = lines[i] ?? "";

    // Fenced code block
    if (line.trimStart().startsWith("```")) {
      const lang = line.trimStart().slice(3).trim();
      const codeLines: string[] = [];
      i++;
      while (i < lines.length && !(lines[i] ?? "").trimStart().startsWith("```")) {
        codeLines.push(lines[i] ?? "");
        i++;
      }
      if (i < lines.length) i++;
      blocks.push(<CodeBlock key={key++} lang={lang} code={codeLines.join("\n")} />);
      continue;
    }

    // Blank line
    if (!line.trim()) {
      i++;
      continue;
    }

    // Horizontal rule
    if (/^\s*(?:---+|===+|\*\*\*+)\s*$/.test(line)) {
      blocks.push(<hr key={key++} className="comp-md-hr" />);
      i++;
      continue;
    }

    // Heading (# .. ####)
    const heading = line.match(/^(#{1,4})\s+(.+)$/);
    if (heading && heading[2]) {
      blocks.push(
        <div key={key++} className="comp-md-heading">
          {renderInline(heading[2])}
        </div>,
      );
      i++;
      continue;
    }

    // Blockquote (> ...)
    if (/^\s*>\s?/.test(line)) {
      const qLines: string[] = [];
      while (i < lines.length && /^\s*>\s?/.test(lines[i] ?? "")) {
        qLines.push((lines[i] ?? "").replace(/^\s*>\s?/, ""));
        i++;
      }
      blocks.push(
        <blockquote key={key++} className="comp-md-quote">
          {qLines.map((qLine, idx) => (
            <Fragment key={idx}>
              {idx > 0 && <br />}
              {renderInline(qLine)}
            </Fragment>
          ))}
        </blockquote>,
      );
      continue;
    }

    // GFM Table (header + separator line)
    if (
      line.includes("|") &&
      i + 1 < lines.length &&
      (lines[i + 1] ?? "").includes("|") &&
      isTableSeparator(lines[i + 1] ?? "")
    ) {
      const headers = splitTableRow(line);
      i += 2;
      const rows: string[][] = [];
      while (i < lines.length && (lines[i] ?? "").includes("|") && (lines[i] ?? "").trim()) {
        rows.push(splitTableRow(lines[i] ?? ""));
        i++;
      }
      blocks.push(
        <div key={key++} className="comp-md-table-wrap">
          <table className="comp-md-table">
            <thead>
              <tr>
                {headers.map((h, hi) => (
                  <th key={hi}>{renderInline(h)}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((r, ri) => (
                <tr key={ri}>
                  {headers.map((_, ci) => (
                    <td key={ci}>{renderInline(r[ci] ?? "")}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>,
      );
      continue;
    }

    // Unordered list (- / *)
    if (/^\s*[-*]\s+/.test(line)) {
      const items: string[] = [];
      while (i < lines.length && /^\s*[-*]\s+/.test(lines[i] ?? "")) {
        items.push((lines[i] ?? "").replace(/^\s*[-*]\s+/, ""));
        i++;
      }
      blocks.push(
        <ul key={key++} className="comp-md-list">
          {items.map((item, idx) => (
            <li key={idx}>{renderInline(item)}</li>
          ))}
        </ul>,
      );
      continue;
    }

    // Ordered list (1. / 2.)
    if (/^\s*\d+\.\s+/.test(line)) {
      const items: string[] = [];
      const start = Math.max(1, Number.parseInt(line.trim(), 10) || 1);
      while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i] ?? "")) {
        items.push((lines[i] ?? "").replace(/^\s*\d+\.\s+/, ""));
        i++;
      }
      blocks.push(
        <ol key={key++} className="comp-md-list" start={start === 1 ? undefined : start}>
          {items.map((item, idx) => (
            <li key={idx}>{renderInline(item)}</li>
          ))}
        </ol>,
      );
      continue;
    }

    // Paragraph (consecutive non-special lines)
    const para: string[] = [];
    while (
      i < lines.length &&
      (lines[i] ?? "").trim() &&
      !(lines[i] ?? "").trimStart().startsWith("```") &&
      !/^#{1,4}\s+/.test(lines[i] ?? "") &&
      !/^\s*>\s?/.test(lines[i] ?? "") &&
      !/^\s*[-*]\s+/.test(lines[i] ?? "") &&
      !/^\s*\d+\.\s+/.test(lines[i] ?? "") &&
      !/^\s*(?:---+|===+|\*\*\*+)\s*$/.test(lines[i] ?? "")
    ) {
      para.push(lines[i] ?? "");
      i++;
    }
    blocks.push(
      <p key={key++} className="comp-md-p">
        {para.map((pLine, idx) => (
          <Fragment key={idx}>
            {idx > 0 && <br />}
            {renderInline(pLine)}
          </Fragment>
        ))}
      </p>,
    );
  }

  return <div className="comp-md">{blocks}</div>;
});

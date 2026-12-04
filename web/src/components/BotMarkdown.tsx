import { Fragment, type ReactNode } from "react";
import { api } from "../api";

function openLocalFile(href: string) {
  void api.openComputerFile(href).catch((err) => {
    console.warn("Failed to open local file:", href, err);
  });
}

function decodeFileLabel(href: string): string {
  try {
    return decodeURIComponent(href.replace(/^file:\/\//, ""));
  } catch {
    return href.replace(/^file:\/\//, "");
  }
}

/** Render inline Markdown (**bold**, *italic*, `code`, [label](https://...|file://...), bare URLs)
 * safely as React elements with zero dangerouslySetInnerHTML. */
function renderInline(text: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  const pattern =
    /(\*\*([^*\n]+?)\*\*|\*([^*\n]+?)\*|`([^`\n]+?)`|\[([^\]\n]+)\]\(((?:https?:\/\/|file:\/\/)[^\s)]+)\)|((?:https?:\/\/|file:\/\/\/)[^\s<>()]+))/g;
  let last = 0;
  let key = 0;
  let match: RegExpExecArray | null;

  while ((match = pattern.exec(text)) !== null) {
    if (match.index > last) {
      nodes.push(text.slice(last, match.index));
    }
    if (match[2] !== undefined) {
      nodes.push(<strong key={key++}>{renderInline(match[2])}</strong>);
    } else if (match[3] !== undefined) {
      nodes.push(<em key={key++}>{match[3]}</em>);
    } else if (match[4] !== undefined) {
      nodes.push(
        <code key={key++} className="mono">
          {match[4]}
        </code>,
      );
    } else if (match[5] !== undefined && match[6] !== undefined) {
      const href = match[6];
      if (href.startsWith("file://")) {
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
            {match[5]}
          </a>,
        );
      } else {
        nodes.push(
          <a key={key++} href={href} target="_blank" rel="noreferrer">
            {match[5]}
          </a>,
        );
      }
    } else if (match[7] !== undefined) {
      const cleaned = match[7].replace(/[.,;:!?)]+$/, "");
      const trailing = match[7].slice(cleaned.length);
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
          <a key={key++} href={cleaned} target="_blank" rel="noreferrer">
            {cleaned}
          </a>,
        );
      }
      if (trailing) nodes.push(trailing);
    }
    last = match.index + match[0].length;
  }

  if (last < text.length) {
    nodes.push(text.slice(last));
  }
  return nodes;
}

export function BotMarkdown({ text }: { text: string }) {
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  const blocks: ReactNode[] = [];
  let i = 0;
  let key = 0;

  while (i < lines.length) {
    const line = lines[i] ?? "";

    // Fenced code block
    if (line.trimStart().startsWith("```")) {
      const codeLines: string[] = [];
      i++;
      while (i < lines.length && !(lines[i] ?? "").trimStart().startsWith("```")) {
        codeLines.push(lines[i] ?? "");
        i++;
      }
      if (i < lines.length) i++;
      blocks.push(
        <pre key={key++} className="comp-md-pre mono">
          <code>{codeLines.join("\n")}</code>
        </pre>,
      );
      continue;
    }

    // Blank line
    if (!line.trim()) {
      i++;
      continue;
    }

    // Heading (# / ## / ###)
    const heading = line.match(/^(#{1,3})\s+(.+)$/);
    if (heading && heading[2]) {
      blocks.push(
        <div key={key++} className="comp-md-heading">
          {renderInline(heading[2])}
        </div>,
      );
      i++;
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
      while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i] ?? "")) {
        items.push((lines[i] ?? "").replace(/^\s*\d+\.\s+/, ""));
        i++;
      }
      blocks.push(
        <ol key={key++} className="comp-md-list">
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
      !/^#{1,3}\s+/.test(lines[i] ?? "") &&
      !/^\s*[-*]\s+/.test(lines[i] ?? "") &&
      !/^\s*\d+\.\s+/.test(lines[i] ?? "")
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
}

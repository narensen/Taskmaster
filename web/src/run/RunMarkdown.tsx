// Safe Markdown for the run transcript, summaries and reasoning. Every piece of prose goes
// through Rich so file paths stay linked and secrets stay masked; only the structural
// Markdown (headings, lists, quotes, code fences, tables, inline emphasis) is interpreted.

import { Fragment, memo, type ReactNode } from "react";
import { ExternalLink, KnownPath, Rich, looksLikePath } from "../paths";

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
      } else if (looksLikePath(href)) {
        nodes.push(<KnownPath key={`${prefix}-p-${key++}`} path={href} />);
      } else {
        nodes.push(
          <ExternalLink key={`${prefix}-a-${key++}`} href={href}>
            {label}
          </ExternalLink>,
        );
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
  return cells.length > 0 && cells.every((cell) => /^:?-{2,}:?$/.test(cell));
}

function isBlockStart(lines: string[], index: number): boolean {
  const line = lines[index] ?? "";
  return (
    !line.trim() ||
    line.trimStart().startsWith("```") ||
    /^(#{1,4})\s+/.test(line) ||
    /^\s*>\s?/.test(line) ||
    /^\s*[-*+]\s+/.test(line) ||
    /^\s*\d+[.)]\s+/.test(line) ||
    /^\s*(?:---+|===+|\*\*\*+)\s*$/.test(line) ||
    (line.includes("|") && index + 1 < lines.length && isTableSeparator(lines[index + 1] ?? ""))
  );
}

export const RunMarkdown = memo(function RunMarkdown({ text }: { text: string }) {
  if (!text.trim()) return null;
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  const blocks: ReactNode[] = [];
  let i = 0;
  let key = 0;

  while (i < lines.length) {
    const line = lines[i] ?? "";

    if (line.trimStart().startsWith("```")) {
      const lang = line.trimStart().slice(3).trim();
      const codeLines: string[] = [];
      i++;
      while (i < lines.length && !(lines[i] ?? "").trimStart().startsWith("```")) {
        codeLines.push(lines[i] ?? "");
        i++;
      }
      if (i < lines.length) i++;
      blocks.push(
        <div key={`b${key++}`} className="run-md-codeblock">
          <div className="run-md-codehead mono small muted">{lang || "code"}</div>
          <pre className="run-md-pre">
            <code>
              <Rich text={codeLines.join("\n")} />
            </code>
          </pre>
        </div>,
      );
      continue;
    }

    if (!line.trim()) {
      i++;
      continue;
    }

    if (/^\s*(?:---+|===+|\*\*\*+)\s*$/.test(line)) {
      blocks.push(<hr key={`b${key++}`} className="run-md-hr" />);
      i++;
      continue;
    }

    const heading = line.match(/^(#{1,4})\s+(.+)$/);
    if (heading && heading[2]) {
      const level = Math.min(6, heading[1]!.length);
      blocks.push(
        <div
          key={`b${key++}`}
          className={`run-md-heading run-md-h${level}`}
          role="heading"
          aria-level={level}
        >
          {renderInline(heading[2], `h${key}`)}
        </div>,
      );
      i++;
      continue;
    }

    if (/^\s*>\s?/.test(line)) {
      const quoteLines: string[] = [];
      while (i < lines.length && /^\s*>\s?/.test(lines[i] ?? "")) {
        quoteLines.push((lines[i] ?? "").replace(/^\s*>\s?/, ""));
        i++;
      }
      blocks.push(
        <blockquote key={`b${key++}`} className="run-md-quote">
          {quoteLines.map((quoteLine, idx) => (
            <Fragment key={idx}>
              {idx > 0 && <br />}
              {renderInline(quoteLine, `q${key}-${idx}`)}
            </Fragment>
          ))}
        </blockquote>,
      );
      continue;
    }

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
        <div key={`b${key++}`} className="run-md-table-wrap">
          <table className="run-md-table">
            <thead>
              <tr>
                {headers.map((header, hi) => (
                  <th key={hi}>{renderInline(header, `th${key}-${hi}`)}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((row, ri) => (
                <tr key={ri}>
                  {headers.map((_, ci) => (
                    <td key={ci}>{renderInline(row[ci] ?? "", `td${key}-${ri}-${ci}`)}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>,
      );
      continue;
    }

    if (/^\s*[-*+]\s+/.test(line)) {
      const items: string[] = [];
      while (i < lines.length && /^\s*[-*+]\s+/.test(lines[i] ?? "")) {
        items.push((lines[i] ?? "").replace(/^\s*[-*+]\s+/, ""));
        i++;
      }
      blocks.push(
        <ul key={`b${key++}`} className="run-md-list">
          {items.map((item, idx) => (
            <li key={idx}>{renderInline(item, `ul${key}-${idx}`)}</li>
          ))}
        </ul>,
      );
      continue;
    }

    if (/^\s*\d+[.)]\s+/.test(line)) {
      const items: string[] = [];
      while (i < lines.length && /^\s*\d+[.)]\s+/.test(lines[i] ?? "")) {
        items.push((lines[i] ?? "").replace(/^\s*\d+[.)]\s+/, ""));
        i++;
      }
      blocks.push(
        <ol key={`b${key++}`} className="run-md-list">
          {items.map((item, idx) => (
            <li key={idx}>{renderInline(item, `ol${key}-${idx}`)}</li>
          ))}
        </ol>,
      );
      continue;
    }

    const para: string[] = [];
    while (i < lines.length && !isBlockStart(lines, i)) {
      para.push(lines[i] ?? "");
      i++;
    }
    if (para.length === 0) {
      // A line that looked like a block starter but did not match above: keep it verbatim.
      para.push(line);
      i++;
    }
    blocks.push(
      <p key={`b${key++}`} className="run-md-p">
        {para.map((paraLine, idx) => (
          <Fragment key={idx}>
            {idx > 0 && <br />}
            {renderInline(paraLine, `p${key}-${idx}`)}
          </Fragment>
        ))}
      </p>,
    );
  }

  return <div className="run-md">{blocks}</div>;
});

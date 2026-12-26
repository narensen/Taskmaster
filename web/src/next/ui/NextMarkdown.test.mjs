import assert from "node:assert/strict";
import path from "node:path";
import { after, before, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB_ROOT = path.resolve(HERE, "../../..");

/** Reference copy of the original one-shot NextMarkdown block parser. */
function referenceParseBlocks(text) {
  const splitRow = (line) =>
    line.trim().replace(/^\|/, "").replace(/\|$/, "").split("|").map((c) => c.trim());
  const isSep = (line) => {
    const cells = splitRow(line);
    return cells.length > 0 && cells.every((c) => /^:?-{2,}:?$/.test(c));
  };
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  const blocks = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i] ?? "";
    if (line.trimStart().startsWith("```")) {
      const lang = line.trimStart().slice(3).trim();
      const codeLines = [];
      i++;
      while (i < lines.length && !(lines[i] ?? "").trimStart().startsWith("```")) {
        codeLines.push(lines[i] ?? "");
        i++;
      }
      if (i < lines.length) i++;
      blocks.push({ kind: "code", lang, code: codeLines.join("\n") });
      continue;
    }
    if (!line.trim()) {
      i++;
      continue;
    }
    if (/^\s*(?:---+|===+|\*\*\*+)\s*$/.test(line)) {
      blocks.push({ kind: "hr" });
      i++;
      continue;
    }
    const heading = line.match(/^(#{1,4})\s+(.+)$/);
    if (heading?.[2]) {
      blocks.push({ kind: "heading", text: heading[2] });
      i++;
      continue;
    }
    if (/^\s*>\s?/.test(line)) {
      const qLines = [];
      while (i < lines.length && /^\s*>\s?/.test(lines[i] ?? "")) {
        qLines.push((lines[i] ?? "").replace(/^\s*>\s?/, ""));
        i++;
      }
      blocks.push({ kind: "quote", lines: qLines });
      continue;
    }
    if (line.includes("|") && i + 1 < lines.length && (lines[i + 1] ?? "").includes("|") && isSep(lines[i + 1] ?? "")) {
      const headers = splitRow(line);
      i += 2;
      const rows = [];
      while (i < lines.length && (lines[i] ?? "").includes("|") && (lines[i] ?? "").trim()) {
        rows.push(splitRow(lines[i] ?? ""));
        i++;
      }
      blocks.push({ kind: "table", headers, rows });
      continue;
    }
    if (/^\s*[-*]\s+/.test(line)) {
      const items = [];
      while (i < lines.length && /^\s*[-*]\s+/.test(lines[i] ?? "")) {
        items.push((lines[i] ?? "").replace(/^\s*[-*]\s+/, ""));
        i++;
      }
      blocks.push({ kind: "ul", items });
      continue;
    }
    if (/^\s*\d+\.\s+/.test(line)) {
      const items = [];
      const start = Math.max(1, Number.parseInt(line.trim(), 10) || 1);
      while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i] ?? "")) {
        items.push((lines[i] ?? "").replace(/^\s*\d+\.\s+/, ""));
        i++;
      }
      blocks.push({ kind: "ol", start, items });
      continue;
    }
    const para = [line];
    i++;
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
    blocks.push({ kind: "p", lines: para });
  }
  return blocks;
}

const SAMPLES = [
  "",
  "   \n\n  ",
  "Plain paragraph with no inline formatting at all.",
  "Two lines\nin the same paragraph.\n\nSecond paragraph.",
  "All done.\n\n## ",
  "## ",
  "### ",
  "#### ",
  "##  ",
  "## \nStill running after partial heading",
  "First line\n## \nNext line",
  "First line\n## Heading right after paragraph\nNext line",
  "# H1\n## H2\n### H3\n#### H4\n##### Not a heading",
  "---\n\n===\n\n***\n\n---not-a-rule",
  "Paragraph\n---\nAfter rule",
  "Paragraph\n---not-hr",
  "> Single quote line",
  "> ",
  "> First quote\n> Second quote with **bold** and `code`\n\nAfter quote",
  "> Quote\nParagraph right after quote",
  "- ",
  "- First item\n- Second *italic* item\n* Third ~~struck~~ item\n\nAfter list",
  "1. ",
  "1. One\n2. Two\n3. Three",
  "4. Starts at four\n5. Five\n\nAfter ordered list",
  "```",
  "```ts\nexport function sum(a: number, b: number) {\n  return a + b;\n}\n```\n\nAfter code.",
  "```py\n# Unclosed fence while streaming\nx = 1\ny = 2",
  "Paragraph\n```\ninline fence\n```\nDone",
  "| Item | Owner | State |\n| --- | :---: | ---: |\n| Task 1 | Priya | done |\n| Task 2 | Sam |\n\nAfter table",
  "Not a table | line\nStill paragraph",
  "Header | Col\n| --- | --- |\nA | B\nParagraph without pipe",
  "Lead line\nHeader | Col\n| --- | --- |\nA | B",
  "CRLF line 1\r\nCRLF line 2\r\n\r\n## CRLF Heading\r\n\r\n- item 1\r\n- item 2\r\n",
  "Lone CR\rkept\r\nDouble CR\r\r\nDone\r",
  "Links: [web](https://example.com/a), [local](src/app.ts:42), [bad](javascript:alert(1)), https://example.com/x., www.example.org, file:///tmp/my%20file.txt, ~/notes.md, /home/user/report.txt)",
  "Inline code: `plain`, `https://example.com`, `/home/user/a.ts`, `src/foo/bar.ts:10`, **nested *em* and `code`**, ![shot](https://example.com/a.png)",
  "Plain with www.example.com and no other punctuation",
  "HTML escape: <script>alert(1)</script> & <img src=x onerror=alert(1)> and `<b>code</b>`\n\n## <Heading & \"Title\">\n\n| Col <1> | Col & 2 |\n| --- | --- |\n| <a>x</a> | y & z |\n\n```html\n<div class=\"x\">a & b</div>\n```\n\n- <li>item</li> & [link <b>txt</b>](https://example.com/?a=1&b=2)",
  [
    "## Result 1",
    "",
    "The build finished and every check passed so I wrote the summary and sent it to the team before the standup began.",
    "",
    "- **First** point about `1`",
    "- Second point",
    "- Third, with a [link](https://example.com/1)",
    "",
    "```ts",
    "export function total(rows: Row[]) {",
    "  return rows.reduce((sum, row) => sum + row.amount, 0);",
    "}",
    "```",
    "",
    "| Item | Owner | State |",
    "| --- | --- | --- |",
    "| Task 0 | Priya | done |",
    "| Task 1 | Priya | done |",
    "",
    "> Verified against main.",
    "",
    "1. Ship it",
    "2. Watch metrics",
  ].join("\n"),
];

describe("NextMarkdown incremental parsing", () => {
  let server;
  let parseMarkdownIncremental;
  let parseMarkdownOneShot;
  let NextMarkdown;
  let NextMarkdownBlocks;

  before(async () => {
    server = await createServer({
      root: WEB_ROOT,
      server: { middlewareMode: true, hmr: false },
      appType: "custom",
      logLevel: "error",
    });
    const blocksMod = await server.ssrLoadModule("/src/next/ui/nextMarkdownBlocks.ts");
    const mdMod = await server.ssrLoadModule("/src/next/ui/NextMarkdown.tsx");
    parseMarkdownIncremental = blocksMod.parseMarkdownIncremental;
    parseMarkdownOneShot = blocksMod.parseMarkdownOneShot;
    NextMarkdown = mdMod.NextMarkdown;
    NextMarkdownBlocks = mdMod.NextMarkdownBlocks;
  });

  after(async () => {
    await server?.close();
  });

  it("matches the original reference parser and one-shot HTML at every character step", () => {
    for (const sample of SAMPLES) {
      let state = null;
      let prevFrozen = [];

      for (let len = 0; len <= sample.length; len++) {
        const prefix = sample.slice(0, len);
        state = parseMarkdownIncremental(state, prefix);

        // Previously frozen blocks must keep object identity across appends.
        assert.ok(state.frozen.length >= prevFrozen.length);
        for (let k = 0; k < prevFrozen.length; k++) {
          assert.equal(state.frozen[k], prevFrozen[k]);
        }
        prevFrozen = state.frozen;

        const expectedBlocks = referenceParseBlocks(prefix);
        assert.deepEqual(state.blocks, expectedBlocks, `mismatch at len=${len} for ${JSON.stringify(sample)}`);
        assert.deepEqual(parseMarkdownOneShot(prefix), expectedBlocks);
      }

      const incrementalHtml = renderToStaticMarkup(
        React.createElement(NextMarkdownBlocks, { blocks: state.blocks }),
      );
      const oneShotHtml = renderToStaticMarkup(
        React.createElement(NextMarkdown, { text: sample }),
      );
      const referenceHtml = renderToStaticMarkup(
        React.createElement(NextMarkdownBlocks, { blocks: referenceParseBlocks(sample) }),
      );
      assert.equal(incrementalHtml, oneShotHtml);
      assert.equal(incrementalHtml, referenceHtml);
    }
  });

  it("freezes finished blocks as a long reply streams", () => {
    const longText = SAMPLES[SAMPLES.length - 1];
    let state = null;
    for (let len = 1; len <= longText.length; len++) {
      state = parseMarkdownIncremental(state, longText.slice(0, len));
    }
    assert.ok(state.frozen.length >= 6, `expected >= 6 frozen blocks, got ${state.frozen.length}`);
    assert.ok(state.open.length <= 2, `expected <= 2 open blocks, got ${state.open.length}`);
  });

  it("escapes raw HTML in blocks and inline spans identically to one-shot rendering", () => {
    const htmlSample = "<script>alert(1)</script>\n\n`<b>raw</b>`\n\n```html\n<img onerror=1>\n```";
    const markup = renderToStaticMarkup(React.createElement(NextMarkdown, { text: htmlSample }));
    assert.ok(!markup.includes("<script>"), "raw <script> must be escaped");
    assert.ok(markup.includes("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert.ok(markup.includes("&lt;b&gt;raw&lt;/b&gt;"));
    assert.ok(markup.includes("&lt;img onerror=1&gt;"));
  });

  it("recovers cleanly on text reset or mid-text edit", () => {
    let state = parseMarkdownIncremental(null, "## First\n\nParagraph one.\n\nParagraph two");
    assert.ok(state.frozen.length >= 2);
    state = parseMarkdownIncremental(state, "");
    assert.deepEqual(state.blocks, []);
    state = parseMarkdownIncremental(state, "## Different\n\nReplaced body");
    assert.deepEqual(state.blocks, referenceParseBlocks("## Different\n\nReplaced body"));
  });
});

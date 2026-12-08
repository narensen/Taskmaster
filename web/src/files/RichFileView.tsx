import { useEffect, useMemo, useState } from "react";
import { Download } from "lucide-react";
import { server, token } from "../api";
import { BotMarkdown } from "../components/BotMarkdown";
import { parseDocx, parseEpub, parsePptx, parseXlsx, unzipEntries } from "./zipReader";

function rawUrl(path: string): string {
  const qs = new URLSearchParams({ path });
  const tok = token();
  if (tok) qs.set("token", tok);
  return `${server()}/api/file/raw?${qs.toString()}`;
}

export function extOf(path: string): string {
  const name = path.split("/").pop() ?? "";
  const dot = name.lastIndexOf(".");
  return dot >= 0 ? name.slice(dot + 1).toLowerCase() : "";
}

export function isRichBinaryExt(ext: string): boolean {
  return [
    "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico", "avif", "heic", "heif",
    "pdf", "epub", "docx", "xlsx", "pptx",
    "mp3", "wav", "ogg", "m4a", "flac", "mp4", "webm", "mov",
    "ttf", "otf", "woff", "woff2",
  ].includes(ext);
}

export function isRichTextExt(ext: string): boolean {
  return ["csv", "tsv", "ipynb", "mmd", "mermaid"].includes(ext);
}

export function isMarkdownExt(ext: string): boolean {
  return ext === "md" || ext === "mdx";
}

export function RichFileView({ path, textContent }: { path: string; textContent?: string }) {
  const ext = extOf(path);
  const src = rawUrl(path);
  const [fit, setFit] = useState(true);
  const [rawMode, setRawMode] = useState(false);

  if (["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico", "avif"].includes(ext)) {
    return (
      <div className="rich-file-wrap">
        <div className="rich-file-bar">
          <button type="button" className="chip small" onClick={() => setFit((f) => !f)}>
            {fit ? "Actual size" : "Fit frame"}
          </button>
          <a href={src} download={path.split("/").pop()} className="chip small row" style={{ gap: 4 }}>
            <Download size={12} /> Download
          </a>
        </div>
        <div className="rich-image-stage">
          <img src={src} alt={path} className={fit ? "fit" : "actual"} />
        </div>
      </div>
    );
  }

  if (ext === "heic" || ext === "heif") {
    return (
      <div className="rich-file-wrap pad">
        <p className="muted small">HEIC/HEIF image preview depends on system codec support.</p>
        <a href={src} download={path.split("/").pop()} className="btn small">
          <Download size={13} /> Download {path.split("/").pop()}
        </a>
      </div>
    );
  }

  if (["mp3", "wav", "ogg", "m4a", "flac"].includes(ext)) {
    return (
      <div className="rich-file-wrap pad">
        <audio controls src={src} style={{ width: "100%", maxWidth: 520 }} />
      </div>
    );
  }

  if (["mp4", "webm", "mov"].includes(ext)) {
    return (
      <div className="rich-file-wrap pad">
        <video controls src={src} style={{ maxWidth: "100%", maxHeight: "70vh", borderRadius: 6 }} />
      </div>
    );
  }

  if (ext === "pdf") {
    return (
      <div className="rich-file-wrap" style={{ height: "100%" }}>
        <div className="rich-file-bar">
          <span className="small muted mono">PDF Document</span>
          <a href={src} download={path.split("/").pop()} className="chip small row" style={{ gap: 4 }}>
            <Download size={12} /> Download
          </a>
        </div>
        <iframe src={src} title={path} style={{ width: "100%", flex: 1, minHeight: 520, border: 0 }} />
      </div>
    );
  }

  if (["ttf", "otf", "woff", "woff2"].includes(ext)) {
    return <FontSpecimenView path={path} src={src} />;
  }

  if (["docx", "xlsx", "pptx", "epub"].includes(ext)) {
    return <ArchiveDocumentView ext={ext} src={src} path={path} />;
  }

  if ((ext === "csv" || ext === "tsv") && textContent !== undefined) {
    const delim = ext === "tsv" ? "\t" : ",";
    const rows = parseDelimited(textContent, delim);
    return <SpreadsheetTable name={path.split("/").pop() ?? ext} rows={rows} />;
  }

  if (ext === "ipynb" && textContent !== undefined) {
    return <NotebookView raw={textContent} />;
  }

  if ((ext === "md" || ext === "mdx" || ext === "mmd" || ext === "mermaid") && textContent !== undefined) {
    const wrapped = ext === "mmd" || ext === "mermaid" ? `\`\`\`mermaid\n${textContent}\n\`\`\`` : textContent;
    return (
      <div className="rich-file-wrap">
        <div className="rich-file-bar">
          <button type="button" className="chip small" onClick={() => setRawMode((r) => !r)}>
            {rawMode ? "Rendered" : "Source"}
          </button>
        </div>
        {rawMode ? (
          <pre className="small mono pad" style={{ whiteSpace: "pre-wrap", margin: 0 }}>{textContent}</pre>
        ) : (
          <div className="pad rich-markdown">
            <BotMarkdown text={wrapped} />
          </div>
        )}
      </div>
    );
  }

  return <HexBinaryView path={path} src={src} />;
}

function HexBinaryView({ path, src }: { path: string; src: string }) {
  const [bytes, setBytes] = useState<Uint8Array | null>(null);
  const [total, setTotal] = useState(0);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    fetch(src)
      .then(async (r) => {
        if (!r.ok) throw new Error(`${r.status} ${r.statusText}`);
        const buf = new Uint8Array(await r.arrayBuffer());
        if (!alive) return;
        setTotal(buf.byteLength);
        setBytes(buf.slice(0, 4096));
      })
      .catch((e) => alive && setErr(e instanceof Error ? e.message : String(e)));
    return () => {
      alive = false;
    };
  }, [src]);

  const dump = useMemo(() => {
    if (!bytes) return "";
    const out: string[] = [];
    for (let off = 0; off < bytes.length; off += 16) {
      const slice = bytes.slice(off, off + 16);
      const hex = Array.from(slice, (b) => b.toString(16).padStart(2, "0")).join(" ");
      const ascii = Array.from(slice, (b) => (b >= 32 && b <= 126 ? String.fromCharCode(b) : ".")).join("");
      out.push(`${off.toString(16).padStart(6, "0")}  ${hex.padEnd(47, " ")}  |${ascii}|`);
    }
    return out.join("\n");
  }, [bytes]);

  return (
    <div className="rich-file-wrap">
      <div className="rich-file-bar">
        <span className="small muted mono">
          Binary ({path.split("/").pop()}){total ? ` · ${total.toLocaleString()} bytes` : ""}
        </span>
        <a href={src} download={path.split("/").pop()} className="chip small row" style={{ gap: 4 }}>
          <Download size={12} /> Download
        </a>
      </div>
      {err ? (
        <p className="pad error-line small">{err}</p>
      ) : !bytes ? (
        <p className="pad muted small">Loading hex preview…</p>
      ) : (
        <pre className="small mono pad" style={{ margin: 0, overflow: "auto", lineHeight: 1.5 }}>
          {dump}
          {total > 4096 ? `\n… (${(total - 4096).toLocaleString()} more bytes)` : ""}
        </pre>
      )}
    </div>
  );
}

function FontSpecimenView({ path, src }: { path: string; src: string }) {
  const family = useMemo(() => `tm-font-${Math.random().toString(36).slice(2, 8)}`, []);
  const [loaded, setLoaded] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    const face = new FontFace(family, `url(${src})`);
    face
      .load()
      .then((f) => {
        if (!alive) return;
        document.fonts.add(f);
        setLoaded(true);
      })
      .catch((e) => alive && setErr(String(e)));
    return () => { alive = false; };
  }, [family, src]);

  return (
    <div className="rich-file-wrap pad stack" style={{ gap: 14 }}>
      <div className="small muted mono">{path} {err ? `(${err})` : loaded ? "· loaded" : "· loading…"}</div>
      <div style={{ fontFamily: loaded ? family : undefined, fontSize: 38, lineHeight: 1.2 }}>
        The quick brown fox jumps over the lazy dog
      </div>
      <div style={{ fontFamily: loaded ? family : undefined, fontSize: 22 }}>
        ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz 0123456789 !@#$%&amp;*()
      </div>
      <div style={{ fontFamily: loaded ? family : undefined, fontSize: 14, color: "var(--muted)" }}>
        const task = await orchestrate(plan, worktrees); // 0O 1lI -&gt; =&gt; != ===
      </div>
    </div>
  );
}

function ArchiveDocumentView({ ext, src, path }: { ext: string; src: string; path: string }) {
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [docx, setDocx] = useState<{ style: string; text: string }[]>([]);
  const [sheets, setSheets] = useState<{ name: string; rows: string[][] }[]>([]);
  const [sheetIdx, setSheetIdx] = useState(0);
  const [slides, setSlides] = useState<{ index: number; blocks: string[] }[]>([]);
  const [epub, setEpub] = useState<{ title: string; chapters: { id: string; text: string }[] } | null>(null);
  const [chapIdx, setChapIdx] = useState(0);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setError(null);
    fetch(src)
      .then((r) => {
        if (!r.ok) throw new Error(`HTTP ${r.status}`);
        return r.arrayBuffer();
      })
      .then((buf) => unzipEntries(buf))
      .then((entries) => {
        if (!alive) return;
        if (ext === "docx") setDocx(parseDocx(entries));
        else if (ext === "xlsx") setSheets(parseXlsx(entries));
        else if (ext === "pptx") setSlides(parsePptx(entries));
        else if (ext === "epub") setEpub(parseEpub(entries));
      })
      .catch((e) => alive && setError(e instanceof Error ? e.message : String(e)))
      .finally(() => alive && setLoading(false));
    return () => { alive = false; };
  }, [ext, src]);

  if (loading) return <div className="pad small muted">Parsing {path.split("/").pop()}…</div>;
  if (error) return <div className="pad error-line">{error}</div>;

  if (ext === "docx") {
    return (
      <div className="rich-file-wrap pad stack" style={{ gap: 8 }}>
        {docx.map((b, i) => (
          <div key={i} className={b.style.startsWith("Heading") ? "strong" : "small"} style={{ fontSize: b.style === "Heading1" ? 18 : undefined }}>
            {b.text}
          </div>
        ))}
        {docx.length === 0 && <div className="muted small">Empty or encrypted Word document.</div>}
      </div>
    );
  }
  if (ext === "xlsx") {
    const activeSheet = sheets[sheetIdx];
    return (
      <div className="rich-file-wrap">
        {sheets.length > 1 && (
          <div className="rich-file-bar">
            {sheets.map((s, i) => (
              <button key={s.name} type="button" className={`chip small ${i === sheetIdx ? "on" : ""}`} onClick={() => setSheetIdx(i)}>
                {s.name}
              </button>
            ))}
          </div>
        )}
        {activeSheet ? <SpreadsheetTable name={activeSheet.name} rows={activeSheet.rows} /> : <div className="pad muted small">No sheets found.</div>}
      </div>
    );
  }
  if (ext === "pptx") {
    return (
      <div className="rich-file-wrap pad stack" style={{ gap: 12 }}>
        {slides.map((s) => (
          <div key={s.index} className="card">
            <div className="small muted mono" style={{ marginBottom: 6 }}>Slide {s.index}</div>
            {s.blocks.map((line, j) => (
              <div key={j} className={j === 0 ? "strong" : "small"} style={{ marginBottom: 4 }}>{line}</div>
            ))}
          </div>
        ))}
      </div>
    );
  }
  if (epub) {
    const chap = epub.chapters[chapIdx];
    return (
      <div className="rich-file-wrap">
        <div className="rich-file-bar">
          <strong className="small">{epub.title}</strong>
          <select aria-label="Chapter" value={chapIdx} onChange={(e) => setChapIdx(Number(e.target.value))}>
            {epub.chapters.map((c, i) => (
              <option key={c.id} value={i}>{c.id.split("/").pop()}</option>
            ))}
          </select>
        </div>
        <pre className="small pad" style={{ whiteSpace: "pre-wrap", margin: 0 }}>{chap?.text ?? "No readable chapters."}</pre>
      </div>
    );
  }
  return null;
}

function SpreadsheetTable({ name, rows }: { name: string; rows: string[][] }) {
  const [filter, setFilter] = useState("");
  const header = rows[0] ?? [];
  const body = rows.slice(1).filter((r) => !filter.trim() || r.some((c) => c.toLowerCase().includes(filter.toLowerCase())));
  return (
    <div className="rich-file-wrap">
      <div className="rich-file-bar">
        <span className="small muted mono">{name} ({rows.length} rows)</span>
        <input value={filter} onChange={(e) => setFilter(e.target.value)} placeholder="Filter rows…" style={{ maxWidth: 200 }} />
      </div>
      <div style={{ overflow: "auto", maxHeight: "70vh" }}>
        <table className="rich-table small mono">
          <thead>
            <tr>{header.map((h, i) => <th key={i}>{h || `Col ${i + 1}`}</th>)}</tr>
          </thead>
          <tbody>
            {body.slice(0, 300).map((r, i) => (
              <tr key={i}>{header.map((_, c) => <td key={c}>{r[c] ?? ""}</td>)}</tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}

function NotebookView({ raw }: { raw: string }) {
  let cells: { cell_type?: string; source?: string | string[]; outputs?: { text?: string | string[] }[] }[] = [];
  try {
    const parsed = JSON.parse(raw) as { cells?: typeof cells };
    cells = parsed.cells ?? [];
  } catch {
    return <pre className="pad small mono">{raw}</pre>;
  }
  return (
    <div className="rich-file-wrap pad stack" style={{ gap: 10 }}>
      {cells.map((cell, i) => {
        const src = Array.isArray(cell.source) ? cell.source.join("") : (cell.source ?? "");
        if (cell.cell_type === "markdown") {
          return (
            <div key={i} className="card">
              <BotMarkdown text={src} />
            </div>
          );
        }
        const out = (cell.outputs ?? []).map((o) => (Array.isArray(o.text) ? o.text.join("") : (o.text ?? ""))).join("\n");
        return (
          <div key={i} className="card">
            <div className="small muted mono" style={{ marginBottom: 4 }}>In [{i + 1}]</div>
            <pre className="small mono" style={{ margin: 0, whiteSpace: "pre-wrap" }}>{src}</pre>
            {out && (
              <pre className="small mono muted" style={{ margin: "6px 0 0", paddingTop: 6, borderTop: "1px solid var(--line)", whiteSpace: "pre-wrap" }}>
                {out}
              </pre>
            )}
          </div>
        );
      })}
    </div>
  );
}

function parseDelimited(text: string, delim: string): string[][] {
  return text
    .split(/\r?\n/)
    .filter((l) => l.length > 0)
    .slice(0, 500)
    .map((line) => line.split(delim));
}

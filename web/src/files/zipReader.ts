// Lightweight browser-native ZIP & Office/EPUB XML extractor built on DecompressionStream('deflate-raw').
// Handles stored (method 0) and deflate (method 8) ZIP archives in pure TypeScript without external runtime dependencies.

const u8 = new TextDecoder("utf-8", { fatal: false });

async function inflateRaw(data: Uint8Array): Promise<Uint8Array> {
  const ds = new DecompressionStream("deflate-raw");
  const writer = ds.writable.getWriter();
  const copy = new Uint8Array(data.byteLength);
  copy.set(data);
  void writer.write(copy).then(() => writer.close());
  const out = await new Response(ds.readable).arrayBuffer();
  return new Uint8Array(out);
}

export async function unzipEntries(buffer: ArrayBuffer): Promise<Map<string, Uint8Array>> {
  const bytes = new Uint8Array(buffer);
  const view = new DataView(buffer);
  // Locate End of Central Directory (0x06054b50) scanning backwards from the end.
  let eocd = -1;
  const minPos = Math.max(0, bytes.length - 65_558);
  for (let i = bytes.length - 22; i >= minPos; i--) {
    if (view.getUint32(i, true) === 0x06054b50) {
      eocd = i;
      break;
    }
  }
  if (eocd < 0) throw new Error("Not a valid ZIP/Office/EPUB archive");
  const totalEntries = view.getUint16(eocd + 10, true);
  const cdOffset = view.getUint32(eocd + 16, true);
  const out = new Map<string, Uint8Array>();

  let pos = cdOffset;
  for (let i = 0; i < totalEntries && pos + 46 <= bytes.length; i++) {
    if (view.getUint32(pos, true) !== 0x02014b50) break;
    const method = view.getUint16(pos + 10, true);
    const compSize = view.getUint32(pos + 20, true);
    const nameLen = view.getUint16(pos + 28, true);
    const extraLen = view.getUint16(pos + 30, true);
    const commentLen = view.getUint16(pos + 32, true);
    const lfhOffset = view.getUint32(pos + 42, true);
    const name = u8.decode(bytes.subarray(pos + 46, pos + 46 + nameLen));
    pos += 46 + nameLen + extraLen + commentLen;

    if (name.endsWith("/") || lfhOffset + 30 > bytes.length) continue;
    if (view.getUint32(lfhOffset, true) !== 0x04034b50) continue;
    const lfhNameLen = view.getUint16(lfhOffset + 26, true);
    const lfhExtraLen = view.getUint16(lfhOffset + 28, true);
    const dataStart = lfhOffset + 30 + lfhNameLen + lfhExtraLen;
    const raw = bytes.subarray(dataStart, dataStart + compSize);
    if (method === 0) {
      out.set(name, raw);
    } else if (method === 8) {
      try {
        out.set(name, await inflateRaw(raw));
      } catch {
        // Skip encrypted or corrupt entries gracefully.
      }
    }
  }
  return out;
}

export function decodeXmlText(raw: Uint8Array | undefined): string {
  return raw ? u8.decode(raw) : "";
}

export function parseDocx(entries: Map<string, Uint8Array>): { style: string; text: string }[] {
  const xml = decodeXmlText(entries.get("word/document.xml"));
  if (!xml) return [];
  const doc = new DOMParser().parseFromString(xml, "application/xml");
  const paragraphs = Array.from(doc.getElementsByTagNameNS("*", "p"));
  const blocks: { style: string; text: string }[] = [];
  for (const p of paragraphs) {
    const pStyleEl = p.getElementsByTagNameNS("*", "pStyle")[0];
    const style = pStyleEl?.getAttribute("w:val") ?? pStyleEl?.getAttribute("val") ?? "Normal";
    const texts = Array.from(p.getElementsByTagNameNS("*", "t")).map((t) => t.textContent ?? "");
    const joined = texts.join("");
    if (joined.trim()) blocks.push({ style, text: joined });
  }
  return blocks;
}

export function parseXlsx(entries: Map<string, Uint8Array>): { name: string; rows: string[][] }[] {
  const sstXml = decodeXmlText(entries.get("xl/sharedStrings.xml"));
  const shared: string[] = [];
  if (sstXml) {
    const doc = new DOMParser().parseFromString(sstXml, "application/xml");
    for (const si of Array.from(doc.getElementsByTagNameNS("*", "si"))) {
      const text = Array.from(si.getElementsByTagNameNS("*", "t"))
        .map((t) => t.textContent ?? "")
        .join("");
      shared.push(text);
    }
  }
  const sheetNames: string[] = [];
  const wbXml = decodeXmlText(entries.get("xl/workbook.xml"));
  if (wbXml) {
    const wbDoc = new DOMParser().parseFromString(wbXml, "application/xml");
    for (const sh of Array.from(wbDoc.getElementsByTagNameNS("*", "sheet"))) {
      sheetNames.push(sh.getAttribute("name") ?? `Sheet ${sheetNames.length + 1}`);
    }
  }
  const sheetPaths = [...entries.keys()]
    .filter((k) => /^xl\/worksheets\/sheet\d+\.xml$/.test(k))
    .sort((a, b) => a.localeCompare(b, undefined, { numeric: true }));

  return sheetPaths.map((path, idx) => {
    const xml = decodeXmlText(entries.get(path));
    const doc = new DOMParser().parseFromString(xml, "application/xml");
    const rows: string[][] = [];
    for (const rowEl of Array.from(doc.getElementsByTagNameNS("*", "row")).slice(0, 500)) {
      const vals: string[] = [];
      for (const c of Array.from(rowEl.getElementsByTagNameNS("*", "c"))) {
        const ref = c.getAttribute("r") ?? "";
        const colIdx = ref ? colLettersToIndex(ref.replace(/\d+$/, "")) : vals.length;
        const ty = c.getAttribute("t") ?? "";
        const vText = c.getElementsByTagNameNS("*", "v")[0]?.textContent ?? "";
        const inlineText = Array.from(c.getElementsByTagNameNS("*", "t"))
          .map((t) => t.textContent ?? "")
          .join("");
        const value = ty === "s" ? (shared[Number(vText)] ?? vText) : inlineText || vText;
        while (vals.length < colIdx) vals.push("");
        vals[colIdx] = value;
      }
      if (vals.length) rows.push(vals);
    }
    return { name: sheetNames[idx] ?? `Sheet ${idx + 1}`, rows };
  });
}

function colLettersToIndex(letters: string): number {
  let n = 0;
  for (const ch of letters.toUpperCase()) {
    n = n * 26 + (ch.charCodeAt(0) - 64);
  }
  return Math.max(0, n - 1);
}

export function parsePptx(entries: Map<string, Uint8Array>): { index: number; blocks: string[] }[] {
  const slidePaths = [...entries.keys()]
    .filter((k) => /^ppt\/slides\/slide\d+\.xml$/.test(k))
    .sort((a, b) => a.localeCompare(b, undefined, { numeric: true }));
  return slidePaths.map((p, idx) => {
    const xml = decodeXmlText(entries.get(p));
    const doc = new DOMParser().parseFromString(xml, "application/xml");
    const paras = Array.from(doc.getElementsByTagNameNS("*", "p"));
    const blocks = paras
      .map((para) =>
        Array.from(para.getElementsByTagNameNS("*", "t"))
          .map((t) => t.textContent ?? "")
          .join(""),
      )
      .filter((s) => s.trim().length > 0);
    return { index: idx + 1, blocks };
  });
}

export function parseEpub(entries: Map<string, Uint8Array>): { title: string; chapters: { id: string; text: string }[] } {
  let opfPath = "";
  const containerXml = decodeXmlText(entries.get("META-INF/container.xml"));
  if (containerXml) {
    const doc = new DOMParser().parseFromString(containerXml, "application/xml");
    opfPath = doc.getElementsByTagName("rootfile")[0]?.getAttribute("full-path") ?? "";
  }
  if (!opfPath) {
    opfPath = [...entries.keys()].find((k) => k.endsWith(".opf")) ?? "";
  }
  const opfBase = opfPath.includes("/") ? opfPath.slice(0, opfPath.lastIndexOf("/") + 1) : "";
  const opfXml = decodeXmlText(entries.get(opfPath));
  let title = "EPUB Document";
  const chapters: { id: string; text: string }[] = [];
  if (opfXml) {
    const opf = new DOMParser().parseFromString(opfXml, "application/xml");
    title = opf.getElementsByTagNameNS("*", "title")[0]?.textContent?.trim() || title;
    const manifest = new Map<string, string>();
    for (const item of Array.from(opf.getElementsByTagNameNS("*", "item"))) {
      const id = item.getAttribute("id");
      const href = item.getAttribute("href");
      if (id && href) manifest.set(id, decodeURIComponent(href));
    }
    for (const itemref of Array.from(opf.getElementsByTagNameNS("*", "itemref"))) {
      const idref = itemref.getAttribute("idref") ?? "";
      const href = manifest.get(idref);
      if (!href) continue;
      const html = decodeXmlText(entries.get(opfBase + href) ?? entries.get(href));
      if (!html) continue;
      const hdoc = new DOMParser().parseFromString(html, "text/html");
      const text = (hdoc.body?.textContent ?? "").replace(/\n{3,}/g, "\n\n").trim();
      if (text) chapters.push({ id: href, text });
    }
  }
  return { title, chapters };
}

// Build the same phone UI into a self-contained, network-independent app shell.
import { build } from "vite";
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
process.env.TM_EMBED = "1";
const root = fileURLToPath(new URL(".", import.meta.url));
const result = await build({
  root,
  publicDir: false,
  build: {
    write: false,
    cssCodeSplit: false,
    // The world's ready-made light is for the computer. The phone works it out itself.
    assetsInlineLimit: (file, content) => !file.endsWith(".bin") && content.length < 2000000,
    rolldownOptions: { output: { codeSplitting: false } },
  },
});
const files = result.output;
const js = files.filter((f) => f.type === "chunk");
if (js.length !== 1) throw Error("Expected one phone JS bundle");
const css = files.find((f) => f.fileName.endsWith(".css")).source;
// Plain ASCII, so the phone keeps the page at one byte a letter instead of two.
const ascii = (text, write) => text.replace(/[^\x00-\x7f]/g, (c) => write(c.charCodeAt(0).toString(16)));
const style = ascii(css, (hex) => `\\${hex} `);
const script = ascii(js[0].code, (hex) => `\\u${hex.padStart(4, "0")}`).replace(/<\/script/gi, "<\\/script");
const html = `<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' 'wasm-unsafe-eval'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src wss://*.supabase.co; base-uri 'none'; form-action 'none'">
<style>${style}</style></head><body><div id="root"></div><script>window.tmHost=__TM_HOST__</script><script type="module">${script}</script></body></html>`;
writeFileSync(
  new URL("../../mobile/phone-shell.json", import.meta.url),
  // `made` tells a newer page from an older one, and `needs` which apps can show it.
  JSON.stringify({ made: Date.now(), needs: JSON.parse(readFileSync(new URL("../../mobile/shell-level.json", import.meta.url), "utf8")).level, html }),
);

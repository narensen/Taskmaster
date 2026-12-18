// Build the same phone UI into a self-contained, network-independent app shell.
import { build } from "vite";
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
process.env.TM_EMBED = "1";
const root = fileURLToPath(new URL(".", import.meta.url));
const result = await build({
  root,
  publicDir: false,
  build: {
    write: false,
    cssCodeSplit: false,
    assetsInlineLimit: 2000000,
    rolldownOptions: { output: { codeSplitting: false } },
  },
});
const files = result.output;
const js = files.filter((f) => f.type === "chunk");
if (js.length !== 1) throw Error("Expected one phone JS bundle");
const css = files.find((f) => f.fileName.endsWith(".css")).source;
const html = `<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' 'wasm-unsafe-eval'; style-src 'unsafe-inline'; img-src data:; font-src data:; connect-src wss://*.supabase.co; base-uri 'none'; form-action 'none'">
<style>${css}</style></head><body><div id="root"></div><script>window.tmHost=__TM_HOST__</script><script type="module">${js[0].code.replace(/<\/script/gi, "<\\/script")}</script></body></html>`;
writeFileSync(
  new URL("../../mobile/phone-shell.json", import.meta.url),
  JSON.stringify({ html }),
);

// Writes the bots' faces for the frame that a bot draws around the real screen (tm-daemon's overlay).
// Run it after a change in src/next/ui/characters.tsx: node web/scripts/overlay-faces.mjs
import { writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createElement as h, Fragment } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

const web = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const vite = await createServer({ root: web, configFile: false, server: { middlewareMode: true }, appType: "custom", logLevel: "error" });
const { CHARACTERS } = await vite.ssrLoadModule("/src/next/ui/characters.tsx");
const faces = {};
for (const [shape, c] of Object.entries(CHARACTERS)) {
  const parts = [c.backSide, c.backTop, c.back, h("g", { fill: "var(--mark-body)" }, c.body), c.front, c.frontSide, c.frontTop];
  const inner = renderToStaticMarkup(h(Fragment, null, ...parts))
    // Drawn by librsvg, which knows no CSS variables. The overlay puts the colours in.
    .replaceAll(/style="([^"]*)"/g, (_, css) => css.split(";").filter(Boolean).map((d) => { const [k, v] = d.split(":"); return `${k.trim()}="${v.trim()}"`; }).join(" "))
    .replaceAll("var(--mark-body)", "@body").replaceAll("var(--mark-shade)", "@shade").replaceAll("var(--mark-light)", "@light");
  faces[shape] = { svg: inner, x: c.eyes.x ?? 24, y: c.eyes.y, gap: c.eyes.gap, scale: c.eyes.scale, pale: Boolean(c.pale), screen: shape === "chad" };
}
writeFileSync(resolve(web, "../crates/tm-daemon/src/overlay/faces.json"), `${JSON.stringify(faces, null, 1)}\n`);
await vite.close();
console.log(Object.keys(faces).length, "faces");

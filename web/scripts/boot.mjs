// Draws the opening screen's pictures from the app's own 3D bot and puts them into index.html: node web/scripts/boot.mjs [folder to look at them]
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const server = await createServer({ root, server: { port: 0, hmr: false }, logLevel: "error" });
await server.listen();
const browser = await chromium.launch({ executablePath: process.env.CHROME ?? "/usr/bin/google-chrome" });
const page = await browser.newPage();
page.on("pageerror", (e) => console.error(e.message));
await page.route("**/boot-studio", (r) => r.fulfill({ contentType: "text/html", body: "<!doctype html><body></body>" }));
await page.goto(`${server.resolvedUrls.local[0]}boot-studio`);
const all = await page.evaluate(async () => (await import("/src/next/world/bootStudio.ts")).drawBoot());
await browser.close();
await server.close();

const file = path.join(root, "index.html");
let html = readFileSync(file, "utf8");
for (const [name, url] of Object.entries(all)) {
  if (process.argv[2]) writeFileSync(path.join(process.argv[2], `${name}.webp`), Buffer.from(url.split(",")[1], "base64"));
  html = html.replace(new RegExp(`--boot-${name}: url\\([^)]*\\)`), `--boot-${name}: url(${url})`);
  console.log(name, Math.round(url.length / 1024), "KB");
}
writeFileSync(file, html);

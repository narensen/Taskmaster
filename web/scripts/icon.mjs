// Draws the app icon from the app's own 3D bot: node web/scripts/icon.mjs <out.png> [--full]
import { writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const [out = "icon.png", full] = process.argv.slice(2);
const server = await createServer({ root: path.resolve(path.dirname(fileURLToPath(import.meta.url)), ".."), server: { port: 0, hmr: false }, logLevel: "error" });
await server.listen();
const browser = await chromium.launch({ executablePath: process.env.CHROME ?? "/usr/bin/google-chrome" });
const page = await browser.newPage();
page.on("pageerror", (e) => console.error(e.message));
await page.route("**/icon-studio", (r) => r.fulfill({ contentType: "text/html", body: "<!doctype html><body></body>" }));
await page.goto(`${server.resolvedUrls.local[0]}icon-studio`);
const url = await page.evaluate(async (full) => {
  const three = await import("/src/next/world/iconStudio.ts");
  return three.drawIcon(1024, full);
}, full === "--full");
writeFileSync(out, Buffer.from(url.split(",")[1], "base64"));
await browser.close();
await server.close();

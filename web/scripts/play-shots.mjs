// Pictures for Google Play, taken of the phone app's own page with the sample computer. Nobody's data can be in them.
//   node web/cloud/embed.mjs && node web/scripts/play-shots.mjs [folder] [wide]
import { chromium } from "@playwright/test";
import { mkdirSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { homedir } from "node:os";
import { fileURLToPath } from "node:url";

registerHooks({ resolve: (what, context, next) => next(/^\.\.?\/[^.]+$/.test(what) ? what + ".ts" : what, context) });
const { demoClient, DEMO } = await import("../../mobile/src/transport/demo.ts");
const here = (path) => fileURLToPath(new URL(path, import.meta.url));
const out = process.argv[2] ?? homedir() + "/Downloads/taskmaster-play/screenshots";
mkdirSync(out, { recursive: true });
const { html } = JSON.parse(readFileSync(here("../../mobile/phone-shell.json"), "utf8"));
const browser = await chromium.launch({
  executablePath: process.env.TASKMASTER_CHROME || "/usr/bin/google-chrome",
  args: ["--use-angle=gl", "--ignore-gpu-blocklist", "--enable-gpu-rasterization"],
});

async function open(dark, size = { width: 405, height: 720 }, scale = 8 / 3) {
  const client = demoClient(DEMO);
  const context = await browser.newContext({ viewport: size, deviceScaleFactor: scale, colorScheme: dark ? "dark" : "light", hasTouch: true, isMobile: true });
  const page = await context.newPage();
  page.on("pageerror", (e) => console.error("page:", e.message));
  await page.exposeFunction("fromPhone", async (raw) => {
    const { id, action, args } = JSON.parse(raw);
    if (!id) return;
    let value = null, error;
    try { value = action === "cloudWorkspace" ? await client.workspace() : await client[action](...args); } catch (e) { error = e.message; }
    await page.evaluate((m) => window.tmReceive?.(m), { id, value, error });
  });
  await page.addInitScript(() => { window.ReactNativeWebView = { postMessage: window.fromPhone }; });
  await page.route("https://taskmaster.invalid/", (r) => r.fulfill({ contentType: "text/html", body: html.replace("__TM_HOST__", () => JSON.stringify({ nativeVoice: true, active: "demo", hosts: [{ id: "demo", name: DEMO.name, direct: true }] })) }));
  await page.goto("https://taskmaster.invalid/");
  await page.getByRole("button", { name: /^Chat with Scout/ }).waitFor();
  await page.locator(".ph-stage[data-live]").waitFor({ timeout: 20000 });
  // The first islands are built over several seconds.
  await page.waitForTimeout(9000);
  return { page, shot: async (name) => { await page.screenshot({ path: `${out}/${name}.png` }); console.log(name); } };
}

async function day() {
  const { page, shot } = await open(false);
  await shot("1-home");
  await page.getByRole("button", { name: /^All islands/ }).click();
  await page.waitForTimeout(3500);
  await shot("2-all-islands");
  await page.keyboard.press("Escape");
}
async function talk() {
  const { page, shot } = await open(false);
  await page.getByRole("button", { name: /^Chat with Scout/ }).click();
  await page.waitForTimeout(1800);
  await page.locator(".ph-scroll").evaluate((el) => { el.scrollTop = 0; });
  await shot("3-chat");
}
async function ask() {
  const { page, shot } = await open(false);
  await page.getByRole("button", { name: /^Chat with Coder/ }).click();
  await page.waitForTimeout(1800);
  await shot("4-asks-you");
}
async function night() {
  const { page, shot } = await open(true);
  await page.getByRole("button", { name: /Routines$/ }).click();
  await page.waitForTimeout(1500);
  await shot("5-routines-dark");
  await page.getByRole("button", { name: /Bots$/ }).last().click();
  await page.waitForTimeout(5000);
  await shot("6-home-dark");
}
/** The wide picture on top of the store page: the same islands, and the name. */
async function wide() {
  const { page } = await open(false, { width: 1024, height: 500 }, 1);
  await page.addStyleTag({ content: `
    .cloud-app { max-width: none !important; }
    .cloud-top, .cloud-nav, .ph-list, .ph-front > :not(.ph-stage), .ph-stage button, .ph-map-title, .ph-map-key { display: none !important; }
    .ph-front, .ph-stage { position: fixed !important; inset: 0 !important; width: auto !important; height: auto !important; max-height: none !important; }
    .ph-stage { left: 285px !important; mask-image: linear-gradient(90deg, transparent, #000 160px); }
    .cloud-app::after, .cloud-app::before { display: none !important; }
    .play-name { position: fixed; z-index: 99; left: 64px; top: 0; bottom: 0; display: flex; flex-direction: column; justify-content: center; }
    .play-name b { font: 700 76px/1 var(--font-display); letter-spacing: -.02em; color: #2a1420; }
    .play-name span { margin-top: 16px; font-size: 28px; line-height: 1.28; font-weight: 500; color: #5a3340; }` });
  await page.evaluate(() => {
    const name = document.createElement("div");
    name.className = "play-name";
    name.innerHTML = "<b>Taskmaster</b><span>Your computer’s AI bots,<br>on your phone</span>";
    document.querySelector(".cloud").append(name);
  });
  await page.waitForTimeout(6000);
  await page.screenshot({ path: `${out}/../feature-1024x500.jpg`, type: "jpeg", quality: 95 });
  console.log("feature");
}
if (process.argv[3] === "wide") { await wide(); await browser.close(); process.exit(0); }

// Two at a time: more would starve the graphics card and leave islands unfinished.
await Promise.all([day(), talk()]);
await Promise.all([ask(), night()]);
await browser.close();

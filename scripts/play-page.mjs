// Writes the privacy policy as a web page, from the same words the app shows.
//   CONTACT=you@example.com node scripts/play-page.mjs out.html
import { writeFileSync } from "node:fs";
import { policy, UPDATED } from "../mobile/src/privacy.ts";

const contact = process.env.CONTACT ?? "";
const out = process.argv[2];
if (!contact || !out) throw Error("Give CONTACT and a file to write.");
const safe = (text) => text.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const body = policy(contact, true).map(({ title, text }) => `<h2>${safe(title)}</h2>\n${text.map((t) => `<p>${safe(t).replaceAll(safe(contact), `<a href="mailto:${safe(contact)}">${safe(contact)}</a>`)}</p>`).join("\n")}`).join("\n");
writeFileSync(out, `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Taskmaster privacy policy</title>
<style>:root{color-scheme:light dark}body{max-width:42rem;margin:0 auto;padding:2.5rem 1.25rem 4rem;font:1.05rem/1.65 system-ui,sans-serif}h1{font-size:2rem;line-height:1.2;margin:0 0 .25rem}h2{font-size:1.2rem;margin:2rem 0 .25rem}p{margin:.5rem 0}</style>
</head><body><h1>Taskmaster privacy policy</h1>
<p>For the Taskmaster app for Android. Last changed: ${UPDATED}.</p>
${body}
</body></html>
`);

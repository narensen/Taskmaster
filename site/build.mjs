// Builds the public site into dist/: the landing page and /releases/.
//
//   node build.mjs             fetch releases from GitHub (cached for 30 minutes in .cache/)
//   node build.mjs --offline   use the cache only
//   TASKMASTER_RELEASES_FILE=list.json node build.mjs   a saved list instead (previews, tests)
//
// Releases are read here, at build time, never by visitors: a page view costs no API call.
// Set GITHUB_TOKEN to raise the API's hourly limit. Benchmark numbers come only from the
// measured results in ../bench/ (results.jsonl and evals/*.json); with none, the section
// says so instead of showing a number.

import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..");
export const REPO = process.env.TASKMASTER_REPO ?? "narensen/Taskmaster";
const CACHE_TTL_MS = 30 * 60 * 1000;
const GITHUB = `https://github.com/${REPO}`;

export function escape(text) {
  return String(text ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
}

/** What a release file is for. `os` is matched against the visitor's computer. */
export function classify(name) {
  const n = name.toLowerCase();
  if (n.endsWith(".sig") || n === "latest.json" || n.endsWith(".sha256") || n === "sha256sums.txt") return null;
  if (n.endsWith(".dmg")) return n.includes("aarch64") || n.includes("arm64") ? { os: "mac-arm", what: "macOS, Apple silicon", order: 1 } : { os: "mac-intel", what: "macOS, Intel", order: 2 };
  if (n.endsWith(".app.tar.gz")) return { os: "mac-update", what: "macOS app archive (for the updater)", order: 9 };
  if (n.endsWith(".msi")) return { os: "windows", what: "Windows installer (.msi)", order: 3 };
  if (n.endsWith("-setup.exe") || n.endsWith(".exe")) return { os: "windows", what: "Windows installer (.exe)", order: 4 };
  if (n.endsWith(".appimage")) return { os: "linux", what: "Linux, AppImage", order: 5 };
  if (n.endsWith(".deb")) return { os: "linux-deb", what: "Linux, Debian and Ubuntu (.deb)", order: 6 };
  if (n.endsWith(".rpm")) return { os: "linux-rpm", what: "Linux, Fedora (.rpm)", order: 7 };
  if (n.endsWith(".tar.gz") && n.includes("linux")) return { os: "linux-server", what: "Linux server, tm-daemon and the app (.tar.gz)", order: 8 };
  return { os: "other", what: name, order: 10 };
}

/** A small, safe Markdown subset for release notes: headings, lists, links, code, paragraphs. */
export function markdown(text) {
  const inline = (s) =>
    escape(s)
      .replace(/`([^`]+)`/g, "<code>$1</code>")
      .replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>")
      .replace(/\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)/g, (_, label, url) => `<a href="${url}">${label}</a>`)
      .replace(/(^|\s)(https?:\/\/[^\s<]+)/g, (_, pre, url) => `${pre}<a href="${url}">${url.replace(/^https:\/\/github\.com\//, "")}</a>`);
  const out = [];
  let list = false;
  // A table: a `| a | b |` header row, a `|---|` rule, then rows. Cells are inline text.
  let table = null;
  const cells = (line) => line.replace(/^\s*\|/, "").replace(/\|\s*$/, "").split("|").map((c) => c.trim());
  const endTable = () => {
    if (!table) return;
    const head = `<thead><tr>${table.head.map((c) => `<th>${inline(c)}</th>`).join("")}</tr></thead>`;
    const body = table.rows.map((r) => `<tr>${r.map((c) => `<td>${inline(c)}</td>`).join("")}</tr>`).join("");
    out.push(`<table>${head}<tbody>${body}</tbody></table>`);
    table = null;
  };
  const lines = String(text ?? "").replace(/\r/g, "").split("\n");
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].trimEnd();
    if (/^\s*\|.*\|\s*$/.test(line)) {
      if (table) {
        table.rows.push(cells(line));
        continue;
      }
      if (/^\s*\|[\s:|-]+\|\s*$/.test(lines[i + 1] ?? "")) {
        if (list) out.push("</ul>"), (list = false);
        table = { head: cells(line), rows: [] };
        i++;
        continue;
      }
    }
    endTable();
    const item = /^\s*[-*] (.*)$/.exec(line);
    if (item) {
      if (!list) out.push("<ul>"), (list = true);
      out.push(`<li>${inline(item[1])}</li>`);
      continue;
    }
    if (list) out.push("</ul>"), (list = false);
    const heading = /^(#{1,4}) (.*)$/.exec(line);
    if (heading) out.push(`<h${Math.min(4, heading[1].length + 2)}>${inline(heading[2])}</h${Math.min(4, heading[1].length + 2)}>`);
    else if (line.trim()) out.push(`<p>${inline(line)}</p>`);
  }
  endTable();
  if (list) out.push("</ul>");
  return out.join("\n");
}

async function getJson(url) {
  const headers = { accept: "application/vnd.github+json", "user-agent": "taskmaster-site" };
  if (process.env.GITHUB_TOKEN) headers.authorization = `Bearer ${process.env.GITHUB_TOKEN}`;
  const res = await fetch(url, { headers });
  if (!res.ok) throw new Error(`${url} answered ${res.status}`);
  return res.json();
}

/** Releases, newest first, each with its files and checksums. Cached in .cache/. */
export async function releases({ offline = false } = {}) {
  // A saved list instead of GitHub: previews and tests.
  if (process.env.TASKMASTER_RELEASES_FILE) return JSON.parse(readFileSync(process.env.TASKMASTER_RELEASES_FILE, "utf8"));
  const cache = join(here, ".cache/releases.json");
  const saved = existsSync(cache) ? JSON.parse(readFileSync(cache, "utf8")) : null;
  if (offline || (saved && Date.now() - saved.at < CACHE_TTL_MS)) return saved?.releases ?? [];
  try {
    const list = await getJson(`https://api.github.com/repos/${REPO}/releases?per_page=30`);
    const out = [];
    for (const r of list.filter((r) => !r.draft)) {
      const sumsAsset = r.assets.find((a) => a.name === "SHA256SUMS.txt");
      let sums = {};
      if (sumsAsset && out.length < 10) {
        try {
          const text = await (await fetch(sumsAsset.browser_download_url, { headers: { "user-agent": "taskmaster-site" } })).text();
          sums = parseSums(text);
        } catch {
          // The page links the file instead.
        }
      }
      out.push({
        tag: r.tag_name,
        name: r.name || r.tag_name,
        date: r.published_at,
        prerelease: r.prerelease,
        notes: r.body ?? "",
        url: r.html_url,
        sumsUrl: sumsAsset?.browser_download_url ?? null,
        files: r.assets.map((a) => ({ name: a.name, url: a.browser_download_url, size: a.size, sha256: sums[a.name] ?? null })),
      });
    }
    mkdirSync(dirname(cache), { recursive: true });
    writeFileSync(cache, JSON.stringify({ at: Date.now(), releases: out }));
    return out;
  } catch (err) {
    console.warn(`releases: ${err.message}; ${saved ? "using the saved list" : "none listed"}`);
    return saved?.releases ?? [];
  }
}

export function parseSums(text) {
  const sums = {};
  for (const line of text.split("\n")) {
    const m = /^([0-9a-f]{64})\s+\*?(.+)$/.exec(line.trim());
    if (m) sums[m[2]] = m[1];
  }
  return sums;
}

/** "Tip jar · Taskmaster, checker off (agy for every role)" from a results line. */
function rowTitle(dir, r) {
  const prompt = existsSync(join(dir, `${r.name}.txt`)) ? readFileSync(join(dir, `${r.name}.txt`), "utf8").split(/[.:\n]/)[0].trim() : r.name;
  const rolesFile = join(dir, r.name, "roles");
  const harnesses = existsSync(rolesFile) ? [...new Set(readFileSync(rolesFile, "utf8").split("\n").filter((l) => l && !l.startsWith("--")))] : [];
  if (r.label.startsWith("single agent")) return `${prompt} · ${r.label}`;
  const setting = r.label.replace(/-/g, " ").replace(/^checker /, "checker ").replace(/^code mode/, "Code Mode");
  const who = harnesses.length === 1 ? ` (${harnesses[0]} for every role)` : harnesses.length ? ` (${harnesses.join(", ")})` : "";
  return `${prompt} · Taskmaster, ${setting}${who}`;
}

/** Measured builds: one row per labelled run in ../bench/. Nothing measured, nothing shown. */
export function measurements(dir = join(root, "bench")) {
  const rows = [];
  const results = join(dir, "results.jsonl");
  if (existsSync(results)) {
    for (const line of readFileSync(results, "utf8").split("\n").filter(Boolean)) {
      const r = JSON.parse(line);
      rows.push({ title: rowTitle(dir, r), name: r.name, label: r.label, seconds: r.seconds, ok: r.ok, calls: r.calls, input: r.input, output: r.output, cache_read: r.cache_read });
    }
  }
  const evals = join(dir, "evals");
  if (existsSync(evals)) {
    for (const file of readdirSync(evals).filter((f) => f.endsWith(".json"))) {
      const e = JSON.parse(readFileSync(join(evals, file), "utf8"));
      for (const side of e.sides ?? []) rows.push(side);
    }
  }
  return rows;
}

const n = (v) => (v == null ? "—" : Number(v).toLocaleString("en-US"));
const mins = (s) => (s == null ? "—" : s >= 90 ? `${(s / 60).toFixed(1)} min` : `${Math.round(s)} s`);

function layout({ title, description, path, body, motion = false }) {
  const nav = (href, label, extra = "") => `<a href="${href}"${path === href ? ' aria-current="page"' : ""}${extra}>${label}</a>`;
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${escape(title)}</title>
<meta name="description" content="${escape(description)}">
<meta name="color-scheme" content="dark light">
<link rel="icon" href="/favicon.ico" sizes="any">
<link rel="icon" type="image/png" href="/favicon-32.png">
<link rel="apple-touch-icon" href="/apple-touch-icon.png">
<link rel="stylesheet" href="/site.css">
<script>try{if(localStorage.getItem("taskmaster-site-theme")==="light")document.documentElement.classList.add("light")}catch(e){}</script>
</head>
<body>
<a class="skip" href="#main">Skip to the content</a>
<header class="top"><div class="wrap">
<a class="brand" href="/"><img src="/icon.png" alt="" width="28" height="28">Taskmaster</a>
<nav aria-label="Site">
${nav("/releases/", "Download")}
${nav(GITHUB, "GitHub", ' class="hide-narrow"')}
<button class="theme" type="button" data-theme aria-pressed="false">Light</button>
</nav>
</div></header>
<main id="main">
${body}
</main>
<footer><div class="wrap">
<span>Taskmaster is MIT licensed.</span>
<a href="${GITHUB}">Source</a>
<a href="/releases/">Releases</a>
<a href="${GITHUB}/issues">Issues</a>
</div></footer>
<script src="/site.js" defer></script>
${motion ? `<script src="/motion.js" defer></script>` : ""}
</body>
</html>
`;
}

export function landing(rows, latest) {
  const table = rows.length
    ? `<div class="table-wrap"><table class="numbers">
<caption>Each row is one build of the same locked plan, timed from approval to done. Planning is left out so every row starts equal.</caption>
<thead><tr><th scope="col">Build</th><th scope="col">Wall time</th><th scope="col">Agent calls</th><th scope="col">Output tokens</th><th scope="col">Fresh input</th><th scope="col">Cache reads</th><th scope="col">Finished</th></tr></thead>
<tbody>
${rows.map((r) => `<tr><th scope="row">${escape(r.title ?? `${r.name}: ${r.label}`)}</th><td>${mins(r.seconds)}</td><td>${n(r.calls)}</td><td>${n(r.output)}</td><td>${n(r.input)}</td><td>${n(r.cache_read)}</td><td>${r.ok ? "yes" : "no"}</td></tr>`).join("\n")}
</tbody></table></div>
<p class="note">Measured on one machine with the harnesses named in each row; the raw results and the prompts are in <a href="${GITHUB}/tree/main/bench"><code>bench/</code></a>, and <code>scripts/bench.sh</code> runs them again.</p>`
    : `<p class="empty">No benchmark has been published yet. When one is, its raw results land in <a href="${GITHUB}/tree/main/bench"><code>bench/</code></a> and show up here, with the harness and the prompt next to every number.</p>`;
  const download = latest ? `/releases/` : `${GITHUB}#quickstart`;
  return layout({
    title: "Taskmaster",
    description: "Taskmaster is a local multi-model coding studio. A master locks the plan, workers build in isolated worktrees, and a different model reviews the result. Computer access stays off until you turn it on.",
    path: "/",
    motion: true,
    body: `<div class="stage"><div class="wrap stage-grid">
<div>
<h1>Several models. One plan. Your machine.</h1>
<p class="lede">Describe the change once. A master locks the contracts. Workers build in separate git worktrees, up to 16 at once. A different model reviews before the run is called done.</p>
<div class="actions">
<a class="button primary" href="${download}">Download${latest ? ` <small>${escape(latest.tag)}</small>` : ""}</a>
<a class="button" href="#install">Install</a>
</div>
<pre class="cmd hero-cmd"><code>./scripts/install.sh &amp;&amp; taskmaster setup &amp;&amp; taskmaster serve .</code></pre>
</div>
<div class="machine" data-state="done" aria-hidden="true">
<div class="machine-bar"><span class="dot"></span><span>taskmaster run</span><span class="live" data-phase>done</span></div>
<p class="prompt"><span>prompt</span>Add a command palette</p>
<ol class="lanes">
<li data-lane="plan"><span>plan</span><b data-status>locked</b><span class="bar"><i></i></span></li>
<li data-lane="api"><span>api</span><b data-status>merged</b><span class="bar"><i></i></span></li>
<li data-lane="ui"><span>palette</span><b data-status>merged</b><span class="bar"><i></i></span></li>
<li data-lane="test"><span>tests</span><b data-status>merged</b><span class="bar"><i></i></span></li>
<li data-lane="check"><span>check</span><b data-status>passed</b><span class="bar"><i></i></span></li>
</ol>
<p class="verdict" data-verdict>review passed</p>
</div>
</div></div>

<section class="band" aria-labelledby="studio"><div class="wrap">
<div class="split">
<div>
<h2 id="studio">Runs stay local</h2>
<p>The terminal (<code>taskmaster</code> or <code>tm</code>), the desktop app, and the web app at <code>127.0.0.1:8737</code> talk to the same daemon. Workers run behind a sandbox. Only the files a unit owns merge back.</p>
<p>Code Mode batches edits and asks the project's own checks. Warm language servers report diagnostics after each write. <code>.flow</code> answers with the code graph instead of whole files.</p>
</div>
<div>
<h2 id="computer">Bots, watches, and your phone</h2>
<p>Bots keep their own instructions, memory, and per-bot connector grants over HTTP, SSE, or stdio with vaulted credentials. Feed and connector watches monitor sources, hold quiet hours, and queue drafts in Inbox for explicit approval before anything is sent.</p>
<p>Computer access stays off until you turn it on. Pair your phone over local Wi-Fi, Tailscale, or cloud relay to review diffs, approve decisions, and steer work by local voice.</p>
</div>
</div>
<figure class="shot">
<img class="dark-only" src="/img/run-dark.png" width="1360" height="860" alt="A finished run: its plan, the token ledger split into output, input and cache, and each agent's work.">
<img class="light-only" src="/img/run-light.png" width="1360" height="860" alt="The same run in the light theme." loading="lazy">
<figcaption>A finished run. Output, input, cache writes, and cache reads are split per agent.</figcaption>
</figure>
</div></section>

<section class="band" aria-labelledby="replay"><div class="wrap">
<h2 id="replay">Inspect every stage of a run</h2>
<div class="replay-shell" data-replay>
<div class="replay-tabs" role="tablist" aria-label="Run stages">
<button type="button" role="tab" aria-selected="true" class="replay-tab is-on" data-replay-tab="plan">1. Locked Plan</button>
<button type="button" role="tab" aria-selected="false" class="replay-tab" data-replay-tab="worktrees">2. Parallel Worktrees</button>
<button type="button" role="tab" aria-selected="false" class="replay-tab" data-replay-tab="review">3. Cross-Model Review</button>
<button type="button" role="tab" aria-selected="false" class="replay-tab" data-replay-tab="preview">4. Live Preview</button>
</div>
<div class="replay-panels">
<div class="replay-panel is-on" data-replay-panel="plan">
<pre class="cmd"><code>contracts/api.ts   -> locked by master before build
unit: auth         -> app/auth/**    (Claude / Codex)
unit: billing      -> app/billing/** (Antigravity / Grok)
unit: tests        -> tests/**       (Verified via Red/Green gate)</code></pre>
<p class="note">Interfaces and acceptance tests lock upfront so parallel workers never collide on shared types.</p>
</div>
<div class="replay-panel" data-replay-panel="worktrees" hidden>
<pre class="cmd"><code>worktree/auth      [bwrap sandbox] -> +142 -12 lines · 4 tests pass
worktree/billing   [bwrap sandbox] -> +198 -24 lines · 6 tests pass
merge-queue        -> fast-forward owned globs cleanly, 0 conflicts</code></pre>
<p class="note">Up to 16 sandboxed git worktrees build concurrently and merge strictly by declared file ownership.</p>
</div>
<div class="replay-panel" data-replay-panel="review" hidden>
<pre class="cmd"><code>Verdict: Verified &amp; scoped · 6 files (+340 -36)
.flow blast radius: 2 downstream modules analyzed · 0 taint warnings
Checks: 3/3 passed · Ready to open PR or deploy</code></pre>
<p class="note">A different provider inspects the assembled diff with graph blast radius and security taint checks before shipping.</p>
</div>
<div class="replay-panel" data-replay-panel="preview" hidden>
<pre class="cmd"><code>Preview server running -> http://127.0.0.1:4173
Design Mode: Click any DOM element -> attaches selector, HTML &amp; computed CSS
Deploy ready: Vercel, Cloudflare Pages, Netlify, or self-hosted LAN/Tailscale</code></pre>
<p class="note">Click directly inside the live preview to refine elements without rewriting file paths or component names.</p>
</div>
</div>
</div>
</div></section>

<section class="band" aria-labelledby="providers"><div class="wrap">
<h2 id="providers">Whoever you already pay</h2>
<ul class="providers">
<li><strong>Claude Code</strong><span>claude</span></li>
<li><strong>Codex</strong><span>codex</span></li>
<li><strong>Grok Build</strong><span>grok</span></li>
<li><strong>Antigravity</strong><span>agy</span></li>
<li><strong>OpenCode</strong><span>opencode</span></li>
<li><strong>OpenRouter</strong><span>HTTPS, no extra CLI</span></li>
</ul>
<p class="note">Master, worker, reviewer, and verifier each pick their own. The reviewer is not the model that wrote the code. <code>--worker auto</code> routes from the local scorecard.</p>
</div></section>

<section class="band" aria-labelledby="numbers"><div class="wrap">
<h2 id="numbers">Measured on one machine</h2>
${table}
</div></section>

<section class="band" id="install" aria-labelledby="get"><div class="wrap install">
<div>
<h2 id="get">Install</h2>
<p class="prose">Desktop builds for macOS, Windows, and Linux, or the daemon from source. Then <code>taskmaster setup</code> and sign in to one provider.</p>
<div class="actions"><a class="button primary" href="${download}">Download</a><a class="button" href="${GITHUB}">Source</a></div>
</div>
<pre class="cmd"><code>./scripts/install.sh
taskmaster setup
taskmaster serve .</code></pre>
</div></section>`,
  });
}

function fileList(release) {
  const files = release.files
    .map((f) => ({ ...f, kind: classify(f.name) }))
    .filter((f) => f.kind && f.kind.os !== "mac-update")
    .sort((a, b) => a.kind.order - b.kind.order);
  if (!files.length) return `<p class="hint">This release has no files to download.</p>`;
  return `<ul class="downloads">
${files
  .map(
    (f) => `<li><a href="${escape(f.url)}" data-os="${f.kind.os}"><span class="what">${escape(f.kind.what)}</span><span class="file">${escape(f.name)}${f.size ? ` · ${(f.size / 1048576).toFixed(1)} MB` : ""}</span></a></li>`,
  )
  .join("\n")}
</ul>`;
}

function sumsBlock(release) {
  const lines = release.files.filter((f) => f.sha256).map((f) => `${f.sha256}  ${f.name}`);
  if (!lines.length && !release.sumsUrl) return "";
  return `<details class="sums"><summary>SHA-256 checksums</summary>
${lines.length ? `<pre>${escape(lines.join("\n"))}</pre>` : ""}
${release.sumsUrl ? `<p class="hint">Check a download with <code>sha256sum -c SHA256SUMS.txt --ignore-missing</code>; the file is <a href="${escape(release.sumsUrl)}">SHA256SUMS.txt</a>.</p>` : ""}
</details>`;
}

const day = (iso) => (iso ? new Date(iso).toISOString().slice(0, 10) : "");

export function releasesPage(list) {
  const [latest, ...older] = list;
  const body = latest
    ? `<div class="latest" data-latest>
<div class="latest-title"><h2>${escape(latest.name)}</h2><span class="hint">released <time datetime="${escape(latest.date)}">${day(latest.date)}</time>${latest.prerelease ? " · pre-release" : ""}</span></div>
${fileList(latest)}
<div class="notes">${markdown(latest.notes)}</div>
${sumsBlock(latest)}
</div>
${older.length ? `<h2>Earlier versions</h2><ul class="older">
${older.map((r) => `<li><details><summary><span class="v">${escape(r.name)}</span><span class="date">${day(r.date)}</span></summary><div class="body">${fileList(r)}<div class="notes">${markdown(r.notes)}</div>${sumsBlock(r)}<p><a href="${escape(r.url)}">On GitHub</a></p></div></details></li>`).join("\n")}
</ul>` : ""}`
    : `<p class="empty">No release is published yet. Until there is one, build Taskmaster from <a href="${GITHUB}#quickstart">the source</a>.</p>`;
  return layout({
    title: "Download Taskmaster",
    description: "Taskmaster releases: the desktop app for macOS and Linux, and tm-daemon for servers, with checksums and release notes.",
    path: "/releases/",
    body: `<div class="wrap">
<div class="releases-head"><h1>Download Taskmaster</h1><p class="hint">The file for this computer is listed first. Every file has a SHA-256 checksum below its release.</p></div>
${body}
</div>`,
  });
}

// One loop: the sample run on the landing page fills, holds, and starts again.
// Reduced motion and a missing machine leave the finished state the HTML already shows.
const MOTION_JS = `(function () {
  var machine = document.querySelector(".machine");
  if (!machine || window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  var bars = machine.querySelectorAll(".bar i");
  var statuses = machine.querySelectorAll("[data-status]");
  var phase = machine.querySelector("[data-phase]");
  var verdict = machine.querySelector("[data-verdict]");
  var rest = ["locked", "merged", "merged", "merged", "passed"];
  var live = ["locking", "running", "running", "running", "running"];
  var steps = [
    { i: 0, at: 280, label: "planning" },
    { i: 1, at: 980, label: "building" },
    { i: 2, at: 1180, label: "building" },
    { i: 3, at: 1380, label: "building" },
    { i: 4, at: 2680, label: "checking" }
  ];
  function play() {
    machine.dataset.state = "run";
    if (verdict) verdict.textContent = "waiting on review";
    if (phase) phase.textContent = "planning";
    statuses.forEach(function (node, i) { node.textContent = i === 0 ? "open" : "queued"; });
    bars.forEach(function (bar) {
      bar.style.transition = "none";
      bar.style.transform = "scaleX(0)";
    });
    requestAnimationFrame(function () {
      requestAnimationFrame(function () {
        bars.forEach(function (bar) { bar.style.transition = ""; });
        steps.forEach(function (step) {
          setTimeout(function () {
            if (phase) phase.textContent = step.label;
            if (statuses[step.i]) statuses[step.i].textContent = live[step.i];
            if (bars[step.i]) bars[step.i].style.transform = "scaleX(1)";
            setTimeout(function () {
              if (statuses[step.i]) statuses[step.i].textContent = rest[step.i];
            }, 520);
          }, step.at);
        });
      });
    });
    setTimeout(function () {
      machine.dataset.state = "done";
      if (phase) phase.textContent = "done";
      if (verdict) verdict.textContent = "review passed";
    }, 4000);
    setTimeout(play, 7600);
  }
  play();
})();
`;

const SITE_JS = `// Theme switch, and the download for this computer first. Nothing else runs here.
(function () {
  var root = document.documentElement;
  var button = document.querySelector("[data-theme]");
  function show() {
    var light = root.classList.contains("light");
    if (button) { button.textContent = light ? "Dark" : "Light"; button.setAttribute("aria-pressed", String(light)); button.setAttribute("aria-label", light ? "Use the dark theme" : "Use the light theme"); }
  }
  if (button) button.addEventListener("click", function () {
    root.classList.toggle("light");
    try { localStorage.setItem("taskmaster-site-theme", root.classList.contains("light") ? "light" : "dark"); } catch (e) {}
    show();
  });
  show();
  document.querySelectorAll("[data-replay]").forEach(function (box) {
    var tabs = box.querySelectorAll("[data-replay-tab]");
    var panels = box.querySelectorAll("[data-replay-panel]");
    tabs.forEach(function (tab) {
      tab.addEventListener("click", function () {
        var target = tab.getAttribute("data-replay-tab");
        tabs.forEach(function (t) {
          var on = t === tab;
          t.classList.toggle("is-on", on);
          t.setAttribute("aria-selected", String(on));
        });
        panels.forEach(function (panel) {
          var on = panel.getAttribute("data-replay-panel") === target;
          panel.classList.toggle("is-on", on);
          if (on) panel.removeAttribute("hidden");
          else panel.setAttribute("hidden", "");
        });
      });
    });
  });
  var ua = navigator.userAgent, platform = (navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || "";
  var os = /Win/i.test(platform) || /Windows/i.test(ua) ? "windows" : /Mac/i.test(platform) || /Mac OS X/i.test(ua) ? "mac" : /Linux|X11/i.test(platform + ua) && !/Android/i.test(ua) ? "linux" : null;
  if (!os) return;
  document.querySelectorAll(".downloads").forEach(function (list) {
    var links = Array.prototype.slice.call(list.querySelectorAll("a[data-os]"));
    var mine = links.filter(function (a) { var k = a.getAttribute("data-os"); return k === os || k.indexOf(os + "-") === 0 && k !== "linux-server"; });
    if (os === "mac" && mine.length > 1) {
      // Apple silicon cannot be told from Intel here for certain; Apple silicon is the default since 2020.
      mine.sort(function (a, b) { return a.getAttribute("data-os") === "mac-arm" ? -1 : 1; });
    }
    if (!mine.length) return;
    var first = mine[0];
    first.classList.add("mine");
    var tag = document.createElement("span");
    tag.className = "yours";
    tag.textContent = "For this computer";
    first.insertBefore(tag, first.firstChild);
    list.insertBefore(first.parentNode, list.firstChild);
  });
})();
`;

export async function build({ offline = false, out = join(here, "dist") } = {}) {
  const list = await releases({ offline });
  const rows = measurements();
  rmSync(out, { recursive: true, force: true });
  mkdirSync(join(out, "releases"), { recursive: true });
  mkdirSync(join(out, "img"), { recursive: true });
  writeFileSync(join(out, "index.html"), landing(rows, list[0] ?? null));
  writeFileSync(join(out, "releases/index.html"), releasesPage(list));
  writeFileSync(join(out, "releases.json"), JSON.stringify(list, null, 2));
  writeFileSync(join(out, "site.js"), SITE_JS);
  writeFileSync(join(out, "motion.js"), MOTION_JS);
  copyFileSync(join(here, "src/site.css"), join(out, "site.css"));
  mkdirSync(join(out, "fonts"), { recursive: true });
  for (const name of ["ubuntu-mono-latin-400-normal.woff2", "ubuntu-mono-latin-700-normal.woff2", "UBUNTU-FONT-LICENCE.txt"]) {
    copyFileSync(join(here, "src/fonts", name), join(out, "fonts", name));
  }
  for (const f of ["icon.png", "favicon.ico", "favicon-32.png", "apple-touch-icon.png"]) copyFileSync(join(root, "assets", f), join(out, f));
  for (const [from, to] of [["33-run-tokens-dark.png", "run-dark.png"], ["33-run-tokens-light.png", "run-light.png"]]) {
    const src = join(root, "assets/screenshots", from);
    if (existsSync(src)) copyFileSync(src, join(out, "img", to));
  }
  return { releases: list.length, measurements: rows.length, out };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const done = await build({ offline: process.argv.includes("--offline") });
  console.log(`site: ${done.releases} release(s), ${done.measurements} measurement(s) -> ${done.out}`);
}

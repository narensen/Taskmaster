<div align="center">

<img src=".github/readme/hero.gif" width="100%" alt="Taskmaster: grey orbital rings circle the Taskmaster emblem while a typed line cycles through asking by chat or voice, watching feeds, reviewing drafts, and coding runs across several repos" />

<br />

# Taskmaster

**A roster of assistant bots on your own machine.**<br />
They chat, watch what you care about, and prepare drafts that wait for your approval.<br />
Everyday chat can stay local. Heavy work goes to your coding CLIs. One local daemon ties it together.

[![CI](https://github.com/narensen/Taskmaster/actions/workflows/ci.yml/badge.svg)](https://github.com/narensen/Taskmaster/actions/workflows/ci.yml)
[![Latest Release](https://img.shields.io/github/v/release/narensen/Taskmaster?display_name=tag&style=flat&color=1f1f1f&labelColor=0a0a0a)](https://github.com/narensen/Taskmaster/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-1f1f1f.svg?style=flat&labelColor=0a0a0a)](LICENSE)
[![Platforms](https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-1f1f1f.svg?style=flat&labelColor=0a0a0a)](#install)
[![Rust](https://img.shields.io/badge/rust-1.93.1%20%C2%B7%202024%20edition-1f1f1f.svg?style=flat&labelColor=0a0a0a)](Cargo.toml)

<p>
  <a href="#local-first-by-default">Local-first</a> ·
  <a href="#bots">Bots</a> ·
  <a href="#themes">Themes</a> ·
  <a href="#drafts-and-inbox">Drafts &amp; Inbox</a> ·
  <a href="#routines-and-watches">Routines &amp; Watches</a> ·
  <a href="#connectors">Connectors</a> ·
  <a href="#voice">Voice</a> ·
  <a href="#devices-and-phone">Devices &amp; Phone</a> ·
  <a href="#coding-runs">Coding Runs</a> ·
  <a href="#quickstart">Quickstart</a> ·
  <a href="#install">Install</a> ·
  <a href="docs/GUIDE.md">Guide</a> ·
  <a href="https://www.taskmaster-commons.duckdns.org">Website</a>
</p>

</div>

---

Open Taskmaster and you land on **Bots**. The built-in **Taskmaster** assistant is always there, and you add more bots by describing what each one should do. Every bot keeps its own instructions, skills, and connector grants. Bots share one memory of you, can hand work to each other, and reach your services only through connectors you grant them.

Everything runs on your machine through one local daemon. The web app, the Tauri desktop app, the terminal (`taskmaster` / `tm`), the TUI, and the phone app all talk to it.

<table>
  <tr>
    <td valign="top" width="33%">
      <strong>Talk locally</strong><br />
      <sub>Bots answer everyday chat with a local Ollama model, streaming live to desktop and phone.</sub>
    </td>
    <td valign="top" width="33%">
      <strong>Decide once</strong><br />
      <sub>Drafts, questions, and approvals collect in Inbox. Nothing outbound leaves until you approve exactly what you reviewed.</sub>
    </td>
    <td valign="top" width="34%">
      <strong>Build in parallel</strong><br />
      <sub>The same daemon still runs the coding studio: locked plans, sandboxed worktrees, cross-model review, and verification.</sub>
    </td>
  </tr>
</table>

---

## Local-first by default

<img src=".github/readme/local-first.svg" width="100%" alt="Diagram: desktop, phone, voice and Orb talk to the Taskmaster daemon on your machine. Everyday chat stays local on Ollama, preferring Llama 3.2 3B, and streams back token by token. Heavy work routes to Claude Code, Codex, Grok Build, OpenCode, OpenRouter, or T3 Code over MCP." />

Bots are provider-independent for conversation. They keep the same personality, memory, skills, and permissions whether a message is answered locally or sent to a cloud model.

| Route | What happens |
| --- | --- |
| **Local chat brain** | Everyday chat that needs no tools runs through Ollama on your PC. Taskmaster prefers **Llama 3.2 3B**, falls back to installed compact models, and lets you pin any installed Ollama model in Settings. |
| **Live streaming everywhere** | Replies stream live as they generate on the desktop app and on paired phones through the relay. Updates are batched so a long answer does not flood the phone or hit the database per token. |
| **Heavy work escalates** | Coding, attachments, tools, live data, T3 Code, and workspace tasks route to your selected provider or T3 MCP instead of the local model. |
| **You choose the fallback** | **Settings → Computer → Computer & Routines → Bot conversations** offers **Local chat only**, **Local first, allow provider fallback**, or **Always use provider**. With local-only on, a missing model fails plainly and never silently calls a provider. |

> The PC running the model stays awake and connected; the phone is the chat surface. Audio stays on the device and only text moves between them.

---

## How a bot works with you

<table>
  <tr>
    <td align="center"><strong>1 · Ask</strong><br /><sub>chat, voice, or phone</sub></td>
    <td align="center">→</td>
    <td align="center"><strong>2 · Work</strong><br /><sub>background job, connectors, watches, coding runs</sub></td>
    <td align="center">→</td>
    <td align="center"><strong>3 · Draft</strong><br /><sub>anything outbound waits</sub></td>
    <td align="center">→</td>
    <td align="center"><strong>4 · Approve</strong><br /><sub>you review it in Inbox</sub></td>
    <td align="center">→</td>
    <td align="center"><strong>5 · Done</strong><br /><sub>sent as reviewed, or a private page</sub></td>
  </tr>
</table>

| Step | What happens |
| --- | --- |
| **Ask** | Message a bot in chat or by voice. Longer work runs as a background job with milestones, and you can ask how it is going, steer it, or stop it while it runs. |
| **Watch** | Give a bot a schedule, a file change, or a feed watch. It scans while you are away and stays quiet when nothing is new. |
| **Draft** | Anything that sends, posts, or writes outward becomes a draft first. |
| **Approve** | Drafts, questions, and routine offers collect in **Inbox**. Nothing outbound goes out until you approve the exact content you reviewed. |

---

## Bots

<table>
  <tr>
    <td width="74%"><img src=".github/readme/bots-desktop.png" alt="The Bots directory on desktop: the Taskmaster assistant featured above Archivist, Operator, and Scout in Obsidian dark theme" /></td>
    <td width="26%"><img src=".github/readme/bots-phone.png" alt="The Bots directory at phone width with bottom navigation for Bots, Routines, Inbox, Devices, and Search" /></td>
  </tr>
</table>

<p align="center"><sub>The Bots directory on desktop and at phone width, in Obsidian dark theme.</sub></p>

- **A default assistant.** The built-in Taskmaster bot always exists and cannot be deleted. Other bots are optional, and each bot has its own chat, greeting, editable welcome prompts, instructions, skills, and avatar.
- **Describe a new bot.** Write what it should watch, which tools it uses, and how it should help, or set it up manually. Bot names are unique, and bots stay linked by a stable ID when you rename them.
- **Progress while it runs.** Running bot jobs show their milestones, and **Check progress** asks for a live status update without interrupting the worker or clearing your draft. **Steer** and **Stop** stay separate actions.
- **One memory, shared.** User memory keeps facts, preferences, and recurring habits across bots, workspaces, and sessions. Secrets are never stored there.
- **Results as private pages.** Longer results can land as private, local markdown pages with citations instead of a wall of chat.
- **Hand-offs.** When a bot meets a login, 2FA, a CAPTCHA, a payment form, or a secret field, it pauses and asks you to finish that step.
- **Computer access is a capability, not the product.** It stays off until you turn on **Local computer use** in Settings. Then a bot can work on **My Screen** or inside an isolated `Xvfb` **Virtual Computer**, and **Stop** is always available.

---

## Themes

Three themes — **Dark**, **Light**, and **White Gold** — plus a dark-mode surface choice. Dark uses near-black **Obsidian** surfaces, white ink, and red accents; **Soft Slate** swaps Obsidian for a softer charcoal. White Gold is warm white traced with fine metallic gold seams.

<table>
  <tr>
    <td width="50%"><img src=".github/readme/chat-obsidian.png" alt="The bot chat welcome screen in Dark theme with Obsidian surfaces, white ink, and red accents" /></td>
    <td width="50%"><img src=".github/readme/chat-white-gold.png" alt="The bot chat welcome screen in White Gold theme with warm white surfaces and fine gold seams" /></td>
  </tr>
  <tr>
    <td align="center"><strong>Dark · Obsidian</strong> · <sub>near-black surfaces, white ink, red accents</sub></td>
    <td align="center"><strong>White Gold</strong> · <sub>warm white surfaces traced with fine metallic gold seams</sub></td>
  </tr>
</table>

Pick a theme from the top bar or under **Settings → Appearance**; the choice persists per browser.

---

## Drafts and Inbox

**Inbox** collects what needs a decision: run approvals, bot questions, draft reviews, and recent watch scans, including quiet scans that found nothing new.

- A draft shows the exact text and where it will go, with **Send**, **Edit**, and **Discard**.
- Sending compares the full reviewed payload with the stored draft, so what goes out is what you approved.
- Tool calls are classified as read-only or outbound. Custom connector tools count as outbound until you mark them read-only, and a changed tool schema resets that decision.
- By default, voice can create, read back, and edit a draft but not send it.

<p align="center">
  <img src=".github/readme/draft-review.png" width="900" alt="Review draft in Inbox: a mail reply draft with Send, Edit, and Discard" />
</p>

---

## Routines and watches

**Routines** holds scheduled work, triggers, file changes, and feed watches, with saved work first.

- **Sources:** RSS, Atom, JSON Feed, ordinary HTML pages, and read-only tools on connectors a bot is granted.
- **Filtering before any model call:** a watch drops items it has already seen, groups posts about the same story, and scores what is left. When nothing survives, the scan ends quietly with no model call.
- **Alerts and digests:** bigger items arrive as an alert with a draft. Smaller keepers wait for a digest time. Quiet hours hold delivery.
- **History:** every scan is recorded, including what was checked and what was new, and paused watches can be resumed.

<p align="center">
  <img src=".github/readme/routines.png" width="900" alt="Routines: a feed watch named Release notes with its schedule, draft replies, and scan history" />
</p>

---

## Connectors

**Connectors** gives bots access to services, and lets you choose which tools need review.

- **Catalog and custom MCP.** Add a connector from the catalog or bring your own MCP server over Streamable HTTP, legacy HTTP+SSE, or stdio. Header values and tokens go into the local vault.
- **Per-bot grants.** A bot can call a tool only with an active grant, checked again when an approved draft runs. A stale editor cannot restore access you revoked.
- **Health you can see.** A connector counts as connected only after a successful tool check, and results expire after 15 minutes.
- **OAuth and discovery.** OAuth 2.1 with PKCE, metadata discovery, token refresh, and a local gateway so agents never see raw upstream tokens.
- **Import what you already use.** Settings scans MCP configs from Claude, Cursor, Antigravity, and Codex and moves literal secrets into the local keychain on import.
- **Taskmaster as an MCP server.** Outside agents can call Taskmaster's own tools with a scoped token:
  ```bash
  claude mcp add --transport http taskmaster http://127.0.0.1:8737/mcp --header "Authorization: Bearer <token>"
  ```

---

## Voice

Voice is opt-in. Talk to a bot from the web app, the desktop app, the floating **Orb**, or the phone.

- **Local speech.** A resident local speech worker uses `faster-whisper` for speech-to-text and Kokoro for text-to-speech, with browser and cloud speech as fallbacks.
- **Wake word.** An optional local wake word works across Orb, the composers, bot chat, and mobile.
- **Text between devices.** Only text moves between phone and laptop. Audio stays on the device.

---

## Devices and phone

**Devices** pairs phones, manages the Chrome extension and Cloud Relay, and connects T3 Code or outside agents.

<table>
  <tr>
    <td width="74%"><img src=".github/readme/devices-desktop.png" alt="Devices on desktop: pairing a phone, the Chrome extension, and Cloud Relay over Supabase" /></td>
    <td width="26%"><img src=".github/readme/devices-phone.png" alt="Devices at phone width" /></td>
  </tr>
</table>

- **Pair a phone** with a one-time link or QR code from Devices. It works once and expires in 10 minutes. The phone connects directly over local Wi-Fi or Tailscale, or through the Supabase Cloud Relay when you are away.
- **T3 Code bridge.** Connect T3 over MCP from Devices with one-click sign-in and automatic verification. From the paired phone's Inbox, **Connect T3 Code** carries the sign-in request and one-time approval back to your computer; the verifier and MCP token stay on the PC.
- **Chrome extension bridge.** Bots can inspect and act in your signed-in Chrome tabs, with approval gates for sensitive actions such as checkout, send, delete, and publish, a blocked-domains list, and a **Pause bot control** switch. See [extension/README.md](extension/README.md).
- **Dexter controls.** Optionally install, start, and stop the local Dexter desktop model from the web app or the phone, including through the relay.
- **Paired devices** can be revoked from the same page.

---

## Coding runs

The same daemon still runs Taskmaster's parallel coding studio. Start a run from Home, the terminal, or an issue. Bots with the code capability get the `.flow` code graph and the T3 Code bridge for coding threads.

<table>
  <tr>
    <td align="center"><strong>Prompt</strong><br /><sub>text, @file, $skill, #issue</sub></td>
    <td align="center">→</td>
    <td align="center"><strong>Plan</strong><br /><sub>contracts and tests locked, then approved</sub></td>
    <td align="center">→</td>
    <td align="center"><strong>Build</strong><br /><sub>up to 16 sandboxed worktrees</sub></td>
    <td align="center">→</td>
    <td align="center"><strong>Merge</strong><br /><sub>owned files only</sub></td>
    <td align="center">→</td>
    <td align="center"><strong>Review</strong><br /><sub>cross-model review and verifier</sub></td>
    <td align="center">→</td>
    <td align="center"><strong>Ship</strong><br /><sub>diff, draft PR, or Undo</sub></td>
  </tr>
</table>

| Area | How it works |
| --- | --- |
| **Locked plans** | Shared interfaces, Dictionary entries, and acceptance tests are committed before workers touch code. |
| **Sandboxed worktrees** | Up to 16 workers build concurrently behind `bubblewrap` (Linux) or Codex sandboxes. The merge queue commits only each unit's owned files. |
| **Multi-repo runs** | One run can span several repositories, each with its own worktree, pinned base commit, checks, and publish target, with per-repo pull request preparation and verified publishing. |
| **Code Mode and warm LSP** | Workers batch edits in a sandboxed `run_code` runtime, while `tsserver`, `pyright`, and `rust-analyzer` report diagnostics on save. |
| **`.flow` code graph** | A local repo graph (BM25, subtokens, trigrams, AST) answers queries, token-budgeted context, blast radius, and static taint, also through `tm-flow mcp`. |
| **Run views** | **Plan**, **Activity**, **Agents**, **Review**, and **Usage** on every run. Review starts at the changed files, and Undo reverts a merged run. |
| **Providers** | Claude Code, Codex, Grok Build, Antigravity (ACP), OpenCode, OpenRouter over HTTPS, the built-in Native Agent, and local Ollama chat. Mix providers per role, race them, or pass `--worker auto` to route from the local scorecard. |

<details>
<summary><strong>More coding-run screenshots</strong></summary>

<br />

| Locked Plan & Contract Approval | Inline Diff Review & Follow-Up Queue |
| :---: | :---: |
| <img src="assets/screenshots/03-locked-plan-approval.png" alt="Locked plan approval card with Dictionary contracts" /> | <img src="assets/screenshots/08-diff-gutter-comment.png" alt="Run diff with inline review gutter comments" /> |

| Interactive Live Preview | Provider Selection & Usage |
| :---: | :---: |
| <img src="assets/screenshots/06-preview-tab.png" alt="Side-by-side worker activity and live code view" /> | <picture><source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/30-providers-dark.png" /><source media="(prefers-color-scheme: light)" srcset="assets/screenshots/30-providers-light.png" /><img src="assets/screenshots/30-providers-dark.png" alt="Provider configuration and model selection" /></picture> |

</details>

---

## Quickstart

Install on Linux (`x86_64` & `aarch64`) in one command, or grab a native desktop build from [Releases](https://github.com/narensen/Taskmaster/releases/latest):

```bash
curl -fsSL https://raw.githubusercontent.com/narensen/Taskmaster/main/scripts/install-online.sh | sh
```

Detect installed CLIs, check your environment, and open the app, where Bots is the landing page:

```bash
taskmaster setup
taskmaster doctor

# Open the web app (http://127.0.0.1:8737) or the native TUI
taskmaster serve .
tm-tui

# Or start a multi-agent coding run from the terminal
taskmaster run "Add dark mode and a command palette, then wire tests"
taskmaster watch
```

---

## Install

Download builds from the [latest GitHub Release](https://github.com/narensen/Taskmaster/releases/latest) (verify `SHA256SUMS.txt`), or use your package manager:

| Platform | Asset / Command | Notes |
| --- | --- | --- |
| **Linux One-Liner** (`x86_64` / `aarch64`) | See [Quickstart](#quickstart) ([install-online.sh](scripts/install-online.sh)) | Installs binaries into `~/.local/bin` and the web app into `~/.local/share/taskmaster/web`. |
| **macOS** (Apple Silicon & Intel) | `Taskmaster_<version>_aarch64.dmg` / `_x64.dmg` or `brew install --cask narensen/tap/taskmaster` | Unsigned DMGs: right-click → **Open** on first launch. Ships signed updater bundles. |
| **Ubuntu / Debian** | `Taskmaster_<version>_amd64.deb` | `sudo apt install ./Taskmaster_<version>_amd64.deb` (`bubblewrap` and `python3-venv` recommended). |
| **Linux AppImage** | `Taskmaster_<version>_amd64.AppImage` | `chmod +x` and run directly on any distro. |
| **Windows** | `Taskmaster_<version>_x64-setup.exe` / `.msi` or `winget install Narensen.Taskmaster` | Native desktop shell with WebView2. |
| **Cargo Binstall** | `cargo binstall tm-daemon` | Pulls prebuilt release tarballs (`x86_64` / `aarch64` Linux). |
| **From Source** | `./scripts/install.sh` | Builds `taskmaster`, `tm`, `tm-daemon`, `tm-review`, `tm-flow`, the web bundle, and an optional disabled user service (`systemd` / `launchd`). |
| **Chrome extension** | Load `extension/` unpacked | See [extension/README.md](extension/README.md). |
| **Phone app** | `cd mobile && npm install && npx expo start` | Expo app for iOS and Android. See [mobile/README.md](mobile/README.md). |

<details>
<summary><strong>CI Headless Code Review (GitHub Action)</strong></summary>

Drop [deploy/github-action/taskmaster-review.yml](deploy/github-action/taskmaster-review.yml) into your workflows to run `tm-review` on pull requests automatically.

</details>

---

## CLI & Terminal UI

| Command | Purpose |
| --- | --- |
| `tm setup` / `tm doctor` | Detect provider CLIs, configure defaults, run preflight diagnostics |
| `tm run ["prompt"]` | Plan, lock contracts, approve, and build (`--mode`: `auto`, `code`, `agent`; `--eval`, `--pair`) |
| `tm ls` / `tm status [<id>]` | Inspect runs, pages, worktree branches, tokens, and USD cost |
| `tm watch [<id>]` | Stream live events and approve or reject waiting plans inline |
| `tm note [<id>] "<text>"` | Steer `master`, `workers`, `reviewer`, `verifier`, or `page:<id>` |
| `tm diff [<id>]` / `tm pr [<id>]` | Inspect the scoped run diff or open a GitHub pull request |
| `tm undo [<id>]` | Cleanly revert a merged run branch |
| `tm serve .` | Serve the web app on `127.0.0.1:8737` (`--lan`, `--tailscale`, `--offline`) |
| `tm-tui` | Native Rust TUI (`1–4` Views: Runs, Transcript, Diff, Git; `--once` supported) |
| `tm update [--check]` | Self-update installed binaries and web bundle from GitHub Releases |
| `tm config` / `tm issue` / `tm logo` | Manage settings, draft a secret-scrubbed issue for a Taskmaster failure, or print the emblem |

More subcommands (`approve`, `reject`, `resume`, `cancel`, `logs`, `preview`, `providers`, `report`) are available via `taskmaster --help`.

---

## Architecture

Taskmaster is a Rust 2024 workspace with a React + Vite web app, a Tauri v2 desktop shell, an Expo phone app, and a Chrome extension:

| Crate / Directory | Role |
| --- | --- |
| [`crates/tm-core`](crates/tm-core) | Pure I/O-free domain logic: run state machine, event log, token ledger, scorecard, session tree |
| [`crates/tm-daemon`](crates/tm-daemon) | HTTP/SSE API, bots, bot jobs, cards and drafts, user memory, watch engine, scheduler, connectors, Devices and relay, Computer access, local Ollama chat, multi-repo runs |
| [`crates/tm-harness`](crates/tm-harness) | Adapters for Claude Code, Codex, Grok Build, Antigravity (ACP), OpenCode, OpenRouter, and Native Agent + sandbox gates |
| [`crates/tm-flow`](crates/tm-flow) | Local hybrid code graph & standalone stdio MCP (`tm-flow mcp`) |
| [`crates/tm-tui`](crates/tm-tui) | Native terminal interface wired to daemon SSE + HTTP API |
| [`crates/tm-review`](crates/tm-review) | Cross-model PR and diff reviewer (CLI & CI ready) |
| [`crates/tm-commons`](crates/tm-commons) | Commons sync & server integration |
| [`crates/tm-dictionary`](crates/tm-dictionary), [`tm-token`](crates/tm-token), [`tm-verify`](crates/tm-verify), [`tm-launcher`](crates/tm-launcher) | Contract Dictionary MCP router, auth/token utilities, smoke/browser verifier, and daemon sidecar launcher |
| [`web/`](web/) | React 19 + TypeScript web app (Vite, Playwright E2E), including the static phone web app in [`web/cloud/`](web/cloud/) |
| [`desktop/src-tauri/`](desktop/src-tauri/) | Tauri v2 desktop wrapper with tray controls, floating Orb window, and updater |
| [`mobile/`](mobile/) | Expo phone app with direct, Supabase Realtime, and durable queue transports |
| [`extension/`](extension/) | Chrome extension bridge for signed-in browser tabs |
| [`supabase/`](supabase/) | Migrations for the phone bridge, bot messages and voice, and extension sync |
| [`site/`](site/) | Static website and releases page ([taskmaster-commons.duckdns.org](https://www.taskmaster-commons.duckdns.org)) |

---

## Configuration & Safety

- **Settings:** Project overrides live in `.taskmaster/config.json`; user defaults live in `~/.taskmaster/config.json` (see [config.example.json](config.example.json)). Telemetry stays off unless explicitly enabled, and secrets and host tokens stay in the OS keychain or mode-`0600` files.
- **Approval before outbound actions:** drafts wait in Inbox, and sending is bound to the reviewed content. Sensitive browser actions ask for approval.
- **Worktree isolation:** Coding workers are confined to isolated worktrees behind OS sandboxes; the merge queue commits strictly within each unit's declared `owned_glob`.
- **Network & offline mode:** Web fetches go through the daemon SSRF guard and are treated as untrusted content. Pass `--offline` or `TASKMASTER_OFFLINE=1` to cut external search, fetch, and advisory lookups.
- **Computer access:** Off by default. Supervise early **My Screen** sessions or prefer **Virtual Computer**, and use **Stop** whenever needed.
- **Local model traffic:** Local chat talks only to the Ollama endpoint on loopback. **Local chat only** fails plainly if the model is missing and never calls a provider; **Local first, allow provider fallback** uses your provider only when local chat cannot start. Tool, attachment, coding, and live-data requests always go to your task provider or T3 MCP.

---

## Benchmarks

Single hidden-test runs (caveats in [docs/BENCHMARKS.md](docs/BENCHMARKS.md); latencies and token usage vary with provider models):

| Benchmark | Setup | Score | Time | Notes |
| --- | --- | ---: | ---: | --- |
| `tinydb` (hidden tests) | Taskmaster (Gemini workers, earlier build) | **24/24** | **~410s** | ~125k uncached input (vs. T3 Code 1,279s and native Antigravity 1,432s at the same score). |
| `calcx` (v2.0, offline, isolated) | Gemini, standard / Code Mode | **24/24** | **199s / 277s** | Standard was faster than TB-15 (245s); Code Mode ran one imports-check repair (vs. TB-15 198s). |
| `calcx` (v2.0, offline, isolated) | Grok Build, Code Mode | **24/24** | **599s** | Down from 1,122s pre-2.0 with 38% less uncached input. |
| `calcx` (v2.0, offline, isolated) | Grok Build, standard | **24/24** | **867–1,086s** | Extra duration came from model generation rather than Taskmaster overhead. |

> *Figures reflect v2.0.0 / v2.0.2 `calcx` runs prior to Computer Access, OpenRouter, local chat, and v2.1+ additions.*

---

## Develop

```bash
# Rust checks & unit tests (CI pins Rust 1.93.1)
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Web app typecheck, bundle build, and Playwright E2E
npm run typecheck --prefix web && npm run build --prefix web
cargo build -p tm-daemon --bins --example ui_fixture
cd web && npm run e2e

# Static phone web app
npm run build:cloud --prefix web && npm run test:cloud --prefix web

# Website build & tests
npm test --prefix site && npm run build:offline --prefix site
```

More documentation: [Architecture & Guide](docs/GUIDE.md) · [Design System](docs/DESIGN_SYSTEM.md) · [Overhaul decisions](docs/overhaul-decisions.md) · [Bots end-goal plan](docs/bots-end-goal-plan.md) · [Roadmap](docs/ROADMAP-round-5.md) · [Releasing](docs/RELEASING.md) · [Changelog](CHANGELOG.md)

## License

MIT — see [LICENSE](LICENSE).

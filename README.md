<p align="center">
  <img src=".github/readme/icon.png" width="84" height="84" alt="Taskmaster logo" />
</p>

<h1 align="center">Taskmaster</h1>

<p align="center">
  <strong>A local multi-model coding studio — and an opt-in Computer agent that can operate your desktop.</strong>
</p>

<p align="center">
  <a href="https://github.com/narensen/Taskmaster/releases/latest"><img src="https://img.shields.io/github/v/release/narensen/Taskmaster?display_name=tag&style=flat-square" alt="Latest release" /></a>
  <a href="https://github.com/narensen/Taskmaster/releases"><img src="https://img.shields.io/github/downloads/narensen/Taskmaster/total?style=flat-square" alt="Release downloads" /></a>
  <a href="https://github.com/narensen/Taskmaster/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/narensen/Taskmaster/ci.yml?branch=main&label=CI&style=flat-square" alt="CI status" /></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" alt="MIT license" /></a>
  <a href="https://github.com/narensen/Taskmaster/releases/latest"><img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey?style=flat-square" alt="macOS, Windows, and Linux" /></a>
  <img src="https://img.shields.io/badge/rust-1.93-orange?logo=rust&style=flat-square" alt="Rust 1.93" />
  <img src="https://img.shields.io/badge/providers-Claude%20Code%20%7C%20Codex%20%7C%20Grok%20Build%20%7C%20Antigravity%20%7C%20OpenCode%20%7C%20OpenRouter-informational?style=flat-square" alt="Supported providers" />
  <a href="https://github.com/narensen/Taskmaster"><img src="https://img.shields.io/github/stars/narensen/Taskmaster?style=flat-square" alt="GitHub stars" /></a>
  <a href="https://github.com/narensen/Taskmaster/commits/main"><img src="https://img.shields.io/github/last-commit/narensen/Taskmaster?style=flat-square" alt="Last commit" /></a>
</p>

<p align="center">
  <a href="https://github.com/narensen/Taskmaster/releases/latest"><strong>Download</strong></a> ·
  <a href="#quickstart">Quickstart</a> ·
  <a href="#computer-access">Computer</a> ·
  <a href="docs/GUIDE.md">Guide</a> ·
  <a href="docs/BENCHMARKS.md">Benchmarks</a> ·
  <a href="https://www.taskmaster-commons.duckdns.org">Website</a>
</p>

---

Taskmaster runs on your machine. You describe a product, a change, or a desktop task once — from the terminal (`taskmaster` / `tm`), the desktop app, the web Studio, or a GitHub/GitLab issue.

For **coding runs**, a master plans the work, locks shared contracts and acceptance tests, and splits the build across isolated git worktrees. Workers run in parallel (up to 16) behind an OS sandbox. A different model reviews the result, and a verifier checks the findings before the run is called done.

For **Computer access** (off until you turn it on), a Computer Team can look at the screen, move a dedicated agent cursor, type, and click — either on your display inside a visible sandbox frame, or on an isolated Virtual Computer (`Xvfb` + a lightweight window manager + a separate Chrome profile).

It drives the coding CLIs already on your machine — **Claude Code**, **Codex**, **Grok Build**, **Antigravity**, and **OpenCode** — and **OpenRouter** directly over HTTPS. Assign a provider and model per role (Master, Mid, Worker, Reviewer, Verifier), or set `--worker auto` to route from your local scorecard.

<p align="center">
  <img src=".github/readme/hero.webp" width="100%" alt="The Taskmaster Run Studio with the composer and a finished run" />
</p>

## Quickstart

```bash
# After installing (see below)
taskmaster setup                  # detect provider CLIs, pick defaults
taskmaster doctor                 # preflight: git, providers, Code Mode, sandbox
taskmaster run "Add dark mode and a command palette, then wire tests"
taskmaster watch                  # stream the live run and approve the plan
```

Or open the Studio:

```bash
taskmaster serve .                # http://127.0.0.1:8737
# tm serve . --lan                 # also listen on the local network
```

In the Studio, start a coding run from the home composer, or turn on **Local computer use** in Settings and open **Computer** in the sidebar.

Print the emblem with `tm logo`. Update an existing install with `tm update` (or `tm update --check`).

## Install

Download a build from the [latest GitHub release](https://github.com/narensen/Taskmaster/releases/latest). The current release is **v2.0.2**. Verify checksums or signatures when the release attaches them.

| Platform | Asset | How to install |
| --- | --- | --- |
| macOS (Apple silicon) | `Taskmaster_<version>_aarch64.dmg` | Open the disk image. If it is unsigned, right-click → Open the first time. |
| macOS (Intel) | `Taskmaster_<version>_x64.dmg` | Same as above. |
| Ubuntu / Debian | `Taskmaster_<version>_amd64.deb` | `sudo apt install ./Taskmaster_<version>_amd64.deb`. `bubblewrap` and `python3-venv` are recommended. |
| Linux (any) | `Taskmaster_<version>_amd64.AppImage` | `chmod +x Taskmaster_<version>_amd64.AppImage && ./Taskmaster_<version>_amd64.AppImage` |
| Windows | `Taskmaster_<version>_x64-setup.exe` or `.msi` | Run the installer. |
| From source | — | `./scripts/install.sh` builds and installs `taskmaster`, `tm`, `tm-daemon`, `tm-review`, the web Studio, and a user service (`systemd` / `launchd`). |

Windows and Intel/Apple-silicon macOS also have signed `Taskmaster_*.app.tar.gz` updater bundles and `latest.json` for the in-app updater.

v2.0.2 does **not** include the headless Linux tarball (`taskmaster-v*-x86_64-linux.tar.gz`) or `SHA256SUMS.txt`; the linux packaging job built the tarball, then failed its install smoke test. Until a later release attaches them, use the `.deb`, the AppImage, or `./scripts/install.sh` on a server.

Then run `taskmaster setup` (or `tm-daemon providers`) and sign in to at least one provider.

## What you get

**Locked plans and contract tests.** Shared interfaces, Dictionary entries, and executable acceptance tests are committed before workers start, so parallel units cannot drift apart. Larger builds run in phases tracked in `PROJECT.md`.

**Sandboxed worktrees.** Up to 16 workers build at once in isolated git worktrees, behind a read-only OS sandbox (`bubblewrap` or the Codex sandbox). Only owned files merge back, through a serialized queue. Units whose dependencies are covered by locked contracts can start early; landed files are live-synced only into units that depend on them.

**Code Mode and warm LSP.** Code Mode is on by default. Workers batch edits in a sandboxed `run_code` runtime and run targeted `test(paths)` / `testAffected` checks. Warm language servers (`tsserver`, `pyright`, `rust-analyzer`) stream diagnostics after each write.

**Contextica / `.flow`.** A local hybrid code graph (BM25, identifier subtokens, trigram vectors, and graph structure) powers `flow_query` / `flow()`, token-budgeted `smart_context`, blast-radius `impact`, and static `taint` traces. `tm-flow mcp` serves the same tools over stdio. On larger brownfield repos, an optional read-only scope scout feeds the planner and falls back to deterministic packing if it fails.

**Studio and live preview.** The web Studio covers New Run, Settings, Gallery, Skills, Connect, reviews, and the run view. Live preview can restart against the current run branch and serve Next.js apps, built SPAs, dev/start/preview servers, or static sites. You can open a run's worktree, or a project file or folder, in the editor on this machine.

**Computer access** (opt-in; see below). Desktop automation, a Virtual Computer, OCR-grounded clicks, human handoff for logins and 2FA, and native PPTX/DOCX tools.

**Web access, Connect, and updates.** Native web search is on by default, with per-role caps. Fetches go through the daemon's SSRF-guarded, cached `web_fetch`. `--offline` or `TASKMASTER_OFFLINE=1` turns all of that off. Connect issues one-time pairing links (the secret stays after `#` in the URL). `tm update` installs a newer GitHub release in place.

**True RSI.** Failures are scored locally. On a Taskmaster or harness error, Taskmaster asks before drafting a secret-scrubbed GitHub issue and will not file it without confirmation.

## Computer access

Off by default. In Settings, turn on **Local computer use**, then open **Computer** in the sidebar (`/computer`).

- **My Screen.** While a session runs, Taskmaster frames the display with matte-black edge borders, a `● Taskmaster Running | Stop` pill, and a separate labeled **Taskmaster** pointer. On GNOME Wayland it uses `xdg-desktop-portal` (`Screenshot` + `RemoteDesktop`); on X11 it uses `xdotool` / `scrot` / `wmctrl` / `xclip`. Clicks can be OCR-grounded (`click_text`, `find_text`) in a 0–1000 normalized coordinate space.
- **Virtual Computer.** An isolated `1920×1080` desktop (`Xvfb` + a lightweight window manager such as openbox, plus a separate Chrome profile) that does not share your host display. Toggle **Virtual** / **My Screen** in the Computer UI. Requires `Xvfb` (and typically `openbox`).
- **Computer Team.** A main agent plus specialist subagents, conversational follow-up memory, and a structured logs drawer.
- **Human intervention.** Logins, 2FA, CAPTCHAs, and payment forms can pause the agent (`request_human_intervention`) and switch the pill to `● Human Needed | Done`.
- **Documents.** Built-in tools can create, inspect, and edit `.pptx` / `.docx` files and show an inline preview (`doc_create_pptx`, `doc_create_docx`, `doc_inspect`, `doc_edit_*`, `doc_build_script`).

Computer use can move the mouse, type, and see the screen you grant it. Start with the Virtual Computer when you can, watch the first sessions, and use **Stop**.

## How a coding run flows

```mermaid
flowchart LR
  A["Prompt / issue"] --> B["Master + .flow Atlas<br/>locks contracts and tests"]
  B --> C{"Approve plan"}
  C -->|Yes| D["Parallel git worktrees<br/>Code Mode + warm LSP"]
  D --> E["Checks and merge queue"]
  E --> F["Cross-model review<br/>and red/green verify"]
  F --> G["Diff / PR / Undo"]
  A -.-> H["Computer Team<br/>opt-in, Settings"]
  H --> I["My Screen sandbox<br/>or Virtual Computer"]
```

## CLI

Install once, then run `taskmaster` or `tm` from a project folder.

| Command | What it does |
| --- | --- |
| `tm setup` / `tm doctor` | Detect provider CLIs, pick defaults, and run preflight checks |
| `tm run ["prompt"]` | Plan, preview, approve, and build (`--mode auto\|code\|agent`) |
| `tm ls` / `tm status [<id>]` | List runs (`--active`, `--limit <n>`) or inspect units, branch, tokens, and cost |
| `tm watch [<id>]` | Stream live phases, events, and agent activity, including approval |
| `tm approve` / `tm reject` | Approve a waiting plan, or reject it with a revised prompt |
| `tm note [<id>] "<text>"` | Steer or queue a note to `master`, `workers`, `reviewer`, `verifier`, or `page:<id>` |
| `tm diff [<id>] [--stat]` | Show the run-branch diff (or one unit with `--page <id>`) |
| `tm pr [<id>]` / `tm undo [<id>]` | Push and open a GitHub PR, or revert a merged run |
| `tm config` / `tm issue` / `tm logo` | Roles, models, approvals, True RSI, or the emblem |
| `tm update [--check]` | Check GitHub Releases and self-update binaries and web assets |
| `tm serve . [--lan \| --tailscale]` | Start the Studio at `http://127.0.0.1:8737` |

`resume`, `cancel`, `logs`, `preview`, `providers`, and `report` are also available. See `taskmaster --help`.

## Providers and configuration

**CLI providers.** Install at least one of Claude Code, Codex, Grok Build, Antigravity, or OpenCode, then run `taskmaster setup` or open **Settings → Providers**.

**OpenRouter.** This one talks to `https://openrouter.ai/api/v1` directly (no extra CLI). Add a key on the Providers page; it is stored locally with mode `0600` (or set the environment variable the setup UI names). Model lists come from OpenRouter's catalog.

**Roles.** Master, Mid, Worker, Reviewer, and Verifier can each have their own provider and model. `--worker auto` routes from the local scorecard.

**Config files.** Project settings live in `.taskmaster/config.json`; user defaults in `~/.taskmaster/config.json`. `config.example.json` in this repo lists the fields. Useful switches:

- `--offline` or `TASKMASTER_OFFLINE=1` — disable web search, fetch, and advisories
- Settings → **Local computer use** — opt in to Computer access (off by default)
- `"prices"` / `"prices_file"`, `TASKMASTER_PRICES`, or `--prices <file>` — price ledger rows for models that do not report USD cost

**Connect and MCP.** On Connect (`/connect`, or `Ctrl+K` → *Pair a phone*), mint a scoped bearer token and attach an outside agent:

```bash
claude mcp add --transport http taskmaster http://127.0.0.1:8737/mcp --header "Authorization: Bearer <token>"
```

You can also add user MCP servers in Settings, and run `tm-flow mcp .` as a standalone retrieval server.

## Safety and isolation

- Coding workers run in isolated git worktrees behind a sandbox (`bubblewrap` on Linux, or the Codex sandbox). The merge queue only takes files a unit owns.
- Web fetches go through the daemon and are framed as untrusted data. `--offline` cuts network access for that run. Code Mode's warm node stays off the network.
- Computer access is **off until you enable it**. Virtual Computer keeps the agent on a separate X display and Chrome profile. Host-screen sessions show a sandbox frame and a Stop control, and can pause for you on login, 2FA, CAPTCHA, or payment pages.
- The coding sandbox is a permission boundary, not a complete hide of the rest of the machine. Treat Computer access, API keys, and paired devices as trusted-operator tools.

## Benchmarks

Single hidden-test runs, with the caveats in [docs/BENCHMARKS.md](docs/BENCHMARKS.md). Times and tokens move with the model.

| Task | Setup | Score | Time | Notes |
| --- | --- | ---: | ---: | --- |
| tinydb (hidden tests) | Taskmaster (Gemini workers, earlier build) | 24/24 | ~410s | ~125k uncached input. T3 Code 1,279s; native Antigravity 1,432s at the same score. |
| calcx (v2.0, offline, isolated) | Gemini, standard / Code Mode | 24/24 | 199s / 277s | Standard was faster than TB-15 (245s) with more input; Code Mode was slower than TB-15 (198s) after one imports-check repair. |
| calcx (v2.0, offline, isolated) | Grok Build, Code Mode | 24/24 | 599s | Down from 1,122s pre-2.0, with 38% less uncached input. |
| calcx (v2.0, offline, isolated) | Grok Build, standard | 24/24 | 867–1,086s | Slower than the pre-2.0 594s run; units ran in parallel, and the extra time was model output, not Taskmaster idle. |

These figures are from the 2.0.0/2.0.2 calcx benches. Computer access, OpenRouter, and the later Studio/document work on main are not in that table.

## Develop

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run typecheck --prefix web && npm run build --prefix web
cd web && npm run e2e
```

CI installs Rust **1.93.1**. See [docs/GUIDE.md](docs/GUIDE.md) for architecture, [docs/ROADMAP.md](docs/ROADMAP.md) for planned work, and [docs/RELEASING.md](docs/RELEASING.md) for how a release is cut and signed. There is no separate contributing guide; small, tested pull requests against `main` are the usual path.

## License

Licensed under **MIT** (`license = "MIT"` in `Cargo.toml`).

<div align="center">

<img src=".github/readme/icon.png" width="96" height="96" alt="Taskmaster emblem" />

# Taskmaster

**A local coding studio for multiple models — with an opt-in Computer agent that stays off until you turn it on.**

[![CI](https://github.com/narensen/Taskmaster/actions/workflows/ci.yml/badge.svg)](https://github.com/narensen/Taskmaster/actions/workflows/ci.yml)
[![Latest Release](https://img.shields.io/github/v/release/narensen/Taskmaster?display_name=tag&style=flat&color=1f1f1f&labelColor=0a0a0a)](https://github.com/narensen/Taskmaster/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-1f1f1f.svg?style=flat&labelColor=0a0a0a)](LICENSE)
[![Platforms](https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-1f1f1f.svg?style=flat&labelColor=0a0a0a)](#install)
[![Rust](https://img.shields.io/badge/rust-1.93.1%20%C2%B7%202024%20edition-1f1f1f.svg?style=flat&labelColor=0a0a0a)](Cargo.toml)

<p>
  <a href="#quickstart">Quickstart</a> ·
  <a href="#install">Install</a> ·
  <a href="#coding-runs">Coding Studio</a> ·
  <a href="#computer-team-opt-in">Computer Team</a> ·
  <a href="#mcp-tools--extensions">MCP & Tools</a> ·
  <a href="#cli--terminal-ui">CLI & TUI</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="docs/GUIDE.md">Guide</a> ·
  <a href="https://www.taskmaster-commons.duckdns.org">Website</a>
</p>

<br />

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/35-home-dark.png" />
  <source media="(prefers-color-scheme: light)" srcset="assets/screenshots/35-home-light.png" />
  <img src="assets/screenshots/35-home-dark.png" width="900" alt="Taskmaster Studio home composer with multi-model role selection" />
</picture>

</div>

---

Describe a product, a change, or a desktop task once — from the terminal (`taskmaster` / `tm`), `tm-tui`, the Tauri desktop app, the web Studio, or a GitHub / GitLab issue. Everything orchestrates locally on your machine.

- **For software builds:** A **Master** plans your request, commits shared interfaces and executable contracts up front, and fans out up to **16 parallel workers** inside isolated git worktrees behind OS sandboxes. A second model reviews the diff, and a verifier confirms every check before merge.
- **For multi-provider freedom:** Drive the coding CLIs already installed — **Claude Code**, **Codex**, **Grok Build**, **Antigravity (ACP)**, and **OpenCode** — or talk directly to **OpenRouter** over HTTPS with no extra CLI. Mix and match providers per role (`master`, `mid`, `worker`, `reviewer`, `verifier`), or pass `--worker auto` to route from your local scorecard.
- **For desktop automation (opt-in):** Keep **Local computer use** off until needed, then run **Computer Team** on your real screen (inside a matte-black sandbox border with a dedicated cursor) or inside an isolated `Xvfb` Virtual Computer.

> Live Studio demo and release showcase: **[taskmaster-commons.duckdns.org](https://www.taskmaster-commons.duckdns.org)**

---

## Quickstart

Install on Linux (`x86_64` & `aarch64`) in one command, or grab a native desktop build from [Releases](https://github.com/narensen/Taskmaster/releases/latest):

```bash
curl -fsSL https://raw.githubusercontent.com/narensen/Taskmaster/main/scripts/install-online.sh | sh
```

Detect installed CLIs, check your environment, and launch either a terminal run or the Studio:

```bash
taskmaster setup
taskmaster doctor

# Start a multi-agent run from the terminal
taskmaster run "Add dark mode and a command palette, then wire tests"
taskmaster watch

# Or launch the Web Studio (http://127.0.0.1:8737) or native TUI
taskmaster serve .
tm-tui
```

---

## Coding Runs

```mermaid
flowchart LR
  P["Prompt, @file / @project, $skill, or #issue"] --> M["Master plans & locks contracts + tests"]
  M --> A{"Approve plan?"}
  A -->|Yes| W["Up to 16 sandboxed git worktrees in parallel"]
  W --> C["Code Mode + warm LSP + targeted checks"]
  C --> Q["Scoped merge queue (owned files only)"]
  Q --> R["Cross-model review & verifier gate"]
  R --> O["Diff, Tour, Draft PR, or One-Click Undo"]
  P -.->|Opt-in in Settings| CT["Computer Team"]
  CT --> D["My Screen (Wayland / X11) or Virtual Desktop"]
```

<details>
<summary><strong>Explore screenshots — Locked Plans &amp; Inline Diff Review</strong></summary>

<br />

| Locked Plan & Contract Approval | Inline Diff Review & Follow-Up Queue |
| :---: | :---: |
| <img src="assets/screenshots/03-locked-plan-approval.png" alt="Locked plan approval card with Dictionary contracts" /> | <img src="assets/screenshots/08-diff-gutter-comment.png" alt="Run diff with inline review gutter comments" /> |

| Interactive Live Preview | Provider Selection & Usage |
| :---: | :---: |
| <img src="assets/screenshots/06-preview-tab.png" alt="Side-by-side worker activity and live code view" /> | <picture><source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/30-providers-dark.png" /><source media="(prefers-color-scheme: light)" srcset="assets/screenshots/30-providers-light.png" /><img src="assets/screenshots/30-providers-dark.png" alt="Provider configuration and model selection" /></picture> |

</details>

### Key Capabilities

| Area | How Taskmaster Works |
| --- | --- |
| **Locked Plans & Phases** | Shared interfaces, Dictionary entries, and acceptance tests are committed before workers touch code. Multi-phase builds track milestone progress in `PROJECT.md`. |
| **Sandboxed Worktrees** | Up to 16 workers build concurrently behind `bubblewrap` (Linux) or Codex sandboxes. Units whose contracts are locked start early; the merge queue strictly commits each unit's owned files. |
| **Code Mode & Warm LSP** | On by default. Workers batch edits inside a sandboxed `run_code` runtime and run targeted checks while `tsserver`, `pyright`, and `rust-analyzer` stream diagnostics on every save. |
| **`.flow` Code Graph** | Deterministic repo graph combining BM25, identifier subtokens, hashed trigram vectors, and graph centrality — answering `flow_query`, token-budgeted `smart_context`, blast-radius `impact`, and static `taint` (also via `tm-flow mcp`). |
| **Five Studio Lenses** | Switch instantaneously on any run: **Mission** (`1`, DAG), **Stream** (`2`, collapsible reasoning + passage citations with *Ask in new run*), **Swarm** (`3`, live worktree matrix), **Review** (`4`, unified/split diff, Hunk apply, & Tour), and **Telemetry** (`5`, session tree, smart compaction, signed share links, & preview portals). |
| **Errorography & Evals** | Model failures are classified by error signature (not brittle text), routed to reliable builders via `--worker auto`, synced across runs with Open Errorography, and benchmarked with `.taskmaster/eval`. |
| **True RSI** | On a Taskmaster or harness runtime failure, Taskmaster offers a secret-scrubbed GitHub issue draft (`tm issue`) — and never submits without your confirmation. |
| **Wire & Host Resilience** | Read-only git polling (`GIT_OPTIONAL_LOCKS=0`), hard-link atomic index stat-cache refreshes, SHA-256 weak ETag `304` caching, preview compaction for large thoughts/tool outputs, and live CPU/memory/disk pressure warnings (`/api/ops/pressure`). |

---

## Computer Team (Opt-In)

Computer access is **disabled by default**. Enable **Local computer use** in Settings, then open **Computer** in the sidebar.

- **My Screen (Host Mode):** Frames your active display inside a matte-black sandbox border with a dedicated cursor and `● Taskmaster Running | Stop` control. Uses `xdg-desktop-portal` (`Screenshot` + `RemoteDesktop`) on GNOME Wayland, and `xdotool`, `scrot`, `wmctrl`, `xclip` on X11.
- **Virtual Computer:** Launches an isolated `1920×1080` `Xvfb` desktop with its own Chrome CDP profile so background automation never touches your personal windows.
- **Multi-Agent Team & Bot Store:** Create specialized bots with customizable instructions, skills, MCP scopes, and 3D avatar rigs, or hand tasks between peer bots.
- **Grounded Action & Interactive Safeguards:** OCR/AT-SPI2 `ui_tree` + `click_text` in a `0–1000` coordinate space, Chrome `browser_batch` actions, `.pptx` / `.docx` / `.xlsx` / PDF document creation, **Muse Canvas** live HTML/SVG previews (`render_ui_preview`), and `use_terminal` with sensitive-command confirmations plus masked on-demand `sudo`/password input (`password_used` redacted, never logged or saved to disk).
- **Human Handoffs:** Encounters with logins, 2FA, CAPTCHAs, payment forms, or secret fields pause cleanly (`request_human_intervention` / `request_secret`) and resume the moment you click **Done** or **Save Secret**.

---

## Supported Providers & Routing

Install at least one provider CLI — or add an [OpenRouter](https://openrouter.ai) API key in **Providers** (stored locally with mode `0600`) — and run `taskmaster setup`.

| Harness | ID | Transport | Notes |
| --- | --- | --- | --- |
| **Claude Code** | `claude` | Local CLI | Full role support, Code Mode, MCP injection |
| **OpenAI Codex** | `codex` | Local CLI | Sandbox integration + reasoning effort selection |
| **Grok Build** | `grok` | Local CLI | Structured `UseTool` unwrapping & cost telemetry |
| **Antigravity** | `agy` | ACP JSON-RPC | Effort-tier routing & `call_mcp_tool` permission unwrapping |
| **OpenCode** | `opencode` | ACP / CLI | Multi-provider backend & USD cost tracking |
| **OpenRouter** | `openrouter` | Direct HTTPS API | Zero-CLI setup, live model catalog, image frames |
| **Native Agent** | `native` | Direct Engine | Built-in harness loop for direct provider APIs |

> Cross-provider races (`race`), mid-run provider/model switching, effort routing, and quota/auth limit detection (exit `75` / `EX_TEMPFAIL` with automatic reset resume) work across every role.

---

## MCP, Tools & Extensions

Taskmaster acts as both an **MCP server** (exposing `.flow`, Dictionary, Computer, and orchestration tools to external agents) and an **MCP client / gateway**:

- **Serve Taskmaster over MCP:** Mint a scoped token in **Connect** (or `Ctrl+K` → *Pair a phone*):
  ```bash
  claude mcp add --transport http taskmaster http://127.0.0.1:8737/mcp --header "Authorization: Bearer <token>"
  ```
  Run `.flow` retrieval standalone via `tm-flow mcp .` over stdio.
- **Auto-Discover & Import Agent MCPs:** Settings → **Tools** scans `.mcp.json`, `~/.claude.json`, `~/.cursor/mcp.json`, Antigravity `mcp_config.json`, and `~/.codex/config.toml` (revealing `env_keys` only) and vaults literal secrets straight into your local keychain on import.
- **Streamable HTTP, OAuth 2.1 PKCE & `/mcp/up/{name}` Gateway:** Supports `.well-known/oauth-protected-resource` + `.well-known/oauth-authorization-server` auto-discovery, token refresh, `${VAR}` / `${VAR:-default}` / `${env:VAR}` substitution, and local gateway proxying so agents never see raw upstream tokens.
- **Hooks, `.claude-plugin` Bundles & Persistent Dev Servers:** Trust-gated lifecycle hooks in `taskmaster.yaml`, local plugin discovery, warm LSP diagnostics, persistent `proc_start` dev servers across agent steps, and sibling worktree PR resolution (`head` / `labels`).

---

## Install

Download signed/checksummed builds from the [latest GitHub Release](https://github.com/narensen/Taskmaster/releases/latest) (verify `SHA256SUMS.txt`), or use your package manager:

| Platform | Asset / Command | Notes |
| --- | --- | --- |
| **Linux One-Liner** (`x86_64` / `aarch64`) | See [Quickstart](#quickstart) ([install-online.sh](scripts/install-online.sh)) | Installs binaries into `~/.local/bin` and Studio into `~/.local/share/taskmaster/web`. Ready for Oracle Always-Free ARM64. |
| **macOS** (Apple Silicon & Intel) | `Taskmaster_<version>_aarch64.dmg` / `_x64.dmg` or `brew install --cask narensen/tap/taskmaster` | Unsigned DMGs: right-click → **Open** on first launch. Ships signed updater bundles. |
| **Ubuntu / Debian** | `Taskmaster_<version>_amd64.deb` | `sudo apt install ./Taskmaster_<version>_amd64.deb` (`bubblewrap` and `python3-venv` recommended). |
| **Linux AppImage** | `Taskmaster_<version>_amd64.AppImage` | `chmod +x` and run directly on any distro. |
| **Windows** | `Taskmaster_<version>_x64-setup.exe` / `.msi` or `winget install Narensen.Taskmaster` | Native desktop shell with WebView2 pinch lock. |
| **Cargo Binstall** | `cargo binstall tm-daemon` | Pulls prebuilt release tarballs (`x86_64` / `aarch64` Linux). |
| **From Source** | `./scripts/install.sh` | Builds `taskmaster`, `tm`, `tm-daemon`, `tm-review`, `tm-flow`, the Studio bundle, and an optional disabled user service (`systemd` / `launchd`). |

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
| `tm serve .` | Serve the Web Studio on `127.0.0.1:8737` (`--lan`, `--tailscale`, `--offline`) |
| `tm-tui` | Sub-10ms native Rust TUI (`1–4` Views: Runs, Transcript, Diff, Git; `--once` supported) |
| `tm update [--check]` | Self-update installed binaries and Studio bundle from GitHub Releases |
| `tm config` / `tm issue` / `tm logo` | Manage settings, file secret-scrubbed True RSI issues, or print the emblem |

More subcommands (`approve`, `reject`, `resume`, `cancel`, `logs`, `preview`, `providers`, `report`) are available via `taskmaster --help`.

---

## Architecture

Taskmaster is a zero-Node runtime workspace written in **Rust 2024** paired with a **React + Vite Studio** and an optional **Tauri v2** desktop shell:

| Crate / Directory | Role |
| --- | --- |
| [`crates/tm-core`](crates/tm-core) | Pure I/O-free domain logic: run state machine, event log, Errorography, token ledger, scorecard, session tree |
| [`crates/tm-daemon`](crates/tm-daemon) | HTTP/SSE API, settings, git worktree & merge loop, Computer Team, scheduler, remote Connect & runner mesh |
| [`crates/tm-harness`](crates/tm-harness) | Adapters for Claude Code, Codex, Grok Build, Antigravity (ACP), OpenCode, OpenRouter, and Native Agent + sandbox gates |
| [`crates/tm-flow`](crates/tm-flow) | Local hybrid code graph (`BM25 + subtokens + trigrams + AST`) & standalone stdio MCP (`tm-flow mcp`) |
| [`crates/tm-tui`](crates/tm-tui) | Native sub-10ms terminal interface wired to daemon SSE + HTTP API |
| [`crates/tm-review`](crates/tm-review) | Cross-model PR and diff reviewer (CLI & CI ready) |
| [`crates/tm-commons`](crates/tm-commons) | Commons sync & server integration |
| [`crates/tm-dictionary`](crates/tm-dictionary), [`tm-token`](crates/tm-token), [`tm-verify`](crates/tm-verify), [`tm-launcher`](crates/tm-launcher) | Contract Dictionary MCP router, auth/token utilities, smoke/browser verifier, and daemon sidecar launcher |
| [`web/`](web/) | React 19 + TypeScript Studio UI (`tsc -b`, Vite, Playwright E2E) |
| [`desktop/src-tauri/`](desktop/src-tauri/) | Tauri v2 desktop wrapper with tray controls, floating Orb window, updater, & WebView zoom locks |
| [`site/`](site/) | Static marketing & live demo site ([taskmaster-commons.duckdns.org](https://www.taskmaster-commons.duckdns.org)) |

---

## Configuration & Safety

- **Settings:** Project overrides live in `.taskmaster/config.json`; user defaults live in `~/.taskmaster/config.json` (see [config.example.json](config.example.json)). Telemetry stays off unless explicitly enabled, and secrets/host tokens stay in OS Keychain / mode-`0600` files (`~/.taskmaster/hosts.json`) — never in exports or agent tool outputs.
- **Worktree Isolation:** Coding workers are confined to isolated worktrees behind OS sandboxes (`bubblewrap` / Codex); `.flow/` and unrelated paths remain protected; the merge queue commits strictly within each unit's declared `owned_glob`.
- **Network & Offline Mode:** Web fetches go through the daemon SSRF guard and are framed as untrusted content. Pass `--offline` or `TASKMASTER_OFFLINE=1` to cut external search, fetch, and advisory lookups.
- **Remote Access:** Pair phones or remote browsers via one-time Connect tokens (secret kept in the `#` fragment), direct owner password sessions, or NAT-safe **Self-Hosted Orb** runners.
- **Explicit Boundaries:** Coding sandboxes and Computer automation are operator tools — supervise initial **My Screen** sessions or prefer **Virtual Computer**, and use the ever-present **Stop** control whenever needed.

---

## Benchmarks

Single hidden-test runs (caveats in [docs/BENCHMARKS.md](docs/BENCHMARKS.md); latencies and token usage vary with provider models):

| Benchmark | Setup | Score | Time | Notes |
| --- | --- | ---: | ---: | --- |
| `tinydb` (hidden tests) | Taskmaster (Gemini workers, earlier build) | **24/24** | **~410s** | ~125k uncached input (vs. T3 Code 1,279s and native Antigravity 1,432s at the same score). |
| `calcx` (v2.0, offline, isolated) | Gemini, standard / Code Mode | **24/24** | **199s / 277s** | Standard was faster than TB-15 (245s); Code Mode ran one imports-check repair (vs. TB-15 198s). |
| `calcx` (v2.0, offline, isolated) | Grok Build, Code Mode | **24/24** | **599s** | Down from 1,122s pre-2.0 with 38% less uncached input. |
| `calcx` (v2.0, offline, isolated) | Grok Build, standard | **24/24** | **867–1,086s** | Extra duration came from model generation rather than Taskmaster overhead. |

> *Figures reflect v2.0.0 / v2.0.2 `calcx` runs prior to Computer Access, OpenRouter, and v2.1+ Studio additions.*

---

## Develop

```bash
# Rust checks & unit tests (CI pins Rust 1.93.1)
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Web Studio typecheck, bundle build, and Playwright E2E
npm run typecheck --prefix web && npm run build --prefix web
cargo build -p tm-daemon --bins --example ui_fixture
cd web && npm run e2e

# Marketing site build & tests
npm test --prefix site && npm run build:offline --prefix site
```

More documentation: [Architecture & Guide](docs/GUIDE.md) · [Design System](docs/DESIGN_SYSTEM.md) · [Roadmap](docs/ROADMAP-round-5.md) · [Releasing](docs/RELEASING.md) · [Changelog](CHANGELOG.md)

## License

MIT — see [LICENSE](LICENSE).

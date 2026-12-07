# Taskmaster

A local studio for several coding models, and a Computer agent that stays off until you turn it on.

You describe a product, a change, or a desktop task once, from the terminal (`taskmaster` / `tm`), the desktop app, the web Studio, or a GitHub or GitLab issue. Taskmaster runs on your machine.

For a coding run, a master plans the work, locks shared contracts and acceptance tests, and splits the build across isolated git worktrees. Workers run in parallel, up to 16, behind an OS sandbox. A different model reviews the result. A verifier checks the findings before the run is called done.

For Computer access, a Computer Team can look at the screen, move a labeled pointer, type, and click. That is either your display inside a visible frame, or an isolated virtual desktop with its own Chrome profile.

It drives the coding CLIs already on the machine: Claude Code, Codex, Grok Build, Antigravity, and OpenCode. OpenRouter is called over HTTPS, with no extra CLI. Each role (master, mid, worker, reviewer, verifier) can use a different provider and model. `--worker auto` routes from the local scorecard.

The public site, including the run that plays on the first screen, is [taskmaster-commons.duckdns.org](https://www.taskmaster-commons.duckdns.org).

[Download](https://github.com/narensen/Taskmaster/releases/latest) · [Guide](docs/GUIDE.md) · [Benchmarks](docs/BENCHMARKS.md) · [Website](https://www.taskmaster-commons.duckdns.org)

![The Taskmaster Run Studio with the composer and a finished run](.github/readme/hero.webp)

## Quickstart

```bash
taskmaster setup
taskmaster doctor
taskmaster run "Add dark mode and a command palette, then wire tests"
taskmaster watch
```

Or open the Studio:

```bash
taskmaster serve .          # http://127.0.0.1:8737
# tm serve . --lan          # also listen on the local network
```

Start a coding run from the home composer. Computer access is a switch in Settings, then **Computer** in the sidebar.

`tm logo` prints the emblem. `tm update` (or `tm update --check`) replaces an existing install.

## Install

Download a build from the [latest release](https://github.com/narensen/Taskmaster/releases/latest). Verify `SHA256SUMS.txt` or the signatures when the release attaches them.

| Platform | Asset | How to install |
| --- | --- | --- |
| macOS (Apple silicon) | `Taskmaster_<version>_aarch64.dmg` | Open the disk image. If it is unsigned, right-click and choose Open the first time. |
| macOS (Intel) | `Taskmaster_<version>_x64.dmg` | Same as above. |
| Ubuntu / Debian | `Taskmaster_<version>_amd64.deb` | `sudo apt install ./Taskmaster_<version>_amd64.deb`. `bubblewrap` and `python3-venv` are recommended. |
| Linux (any) | `Taskmaster_<version>_amd64.AppImage` | `chmod +x` the file, then run it. |
| Windows | `Taskmaster_<version>_x64-setup.exe` or `.msi` | Run the installer. |
| Linux server (headless) | `taskmaster-v<version>-x86_64-linux.tar.gz` | Unpack and run `./install.sh`. That puts binaries in `~/.local/bin` and the Studio in `~/.local/share/taskmaster/web`. |
| From source | — | `./scripts/install.sh` builds `taskmaster`, `tm`, `tm-daemon`, `tm-review`, `tm-flow`, the Studio, and a user service (`systemd` or `launchd`). The service is installed disabled. |

Windows and both macOS architectures also ship signed `Taskmaster_*.app.tar.gz` updater bundles and `latest.json` for the in-app updater.

Then run `taskmaster setup` and sign in to at least one provider.

## What you get

**Locked plans.** Shared interfaces, Dictionary entries, and executable acceptance tests are committed before workers start. Larger builds run in phases tracked in `PROJECT.md`.

**Sandboxed worktrees.** Up to 16 workers build at once. The merge queue takes only the files a unit owns. Units whose dependencies are covered by locked contracts can start early.

**Code Mode and warm LSP.** On by default. Workers batch edits in a sandboxed `run_code` runtime and run targeted checks. `tsserver`, `pyright`, and `rust-analyzer` stream diagnostics after each write.

**`.flow`.** A local code graph (BM25, identifier subtokens, trigram vectors, and graph structure) answers `flow_query`, token-budgeted `smart_context`, blast-radius `impact`, and static `taint`. `tm-flow mcp` serves the same tools over stdio.

**Studio.** New Run, Settings, Gallery, Skills, Connect, reviews, and the run view. Live preview can follow the current run branch. You can open a run's worktree in the editor on this machine.

**Skills.** Project skills and the ones already installed for Claude, Codex, Cursor, and the other CLIs can be attached to a page. The agent reads that `SKILL.md` before it starts.

**Web, Connect, updates.** Native web search is on by default, with per-role caps. Fetches go through the daemon. `--offline` or `TASKMASTER_OFFLINE=1` turns that off. Connect mints a one-time pairing link. The secret stays after `#` in the URL.

**True RSI.** Failures are scored locally. On a Taskmaster or harness error, Taskmaster asks before drafting a secret-scrubbed GitHub issue, and will not file it without confirmation.

## Computer access

Off by default. In Settings, turn on **Local computer use**, then open **Computer**.

- **My Screen.** While a session runs, the display gets a matte-black frame, a Stop control, and a separate Taskmaster pointer. GNOME Wayland uses `xdg-desktop-portal`. X11 uses `xdotool`, `scrot`, `wmctrl`, and `xclip`. Clicks can be grounded on visible text (`click_text`, `find_text`) in a 0–1000 coordinate space.
- **Virtual Computer.** An isolated 1920×1080 desktop (`Xvfb`, a lightweight window manager, a separate Chrome profile). It does not share the host display. Requires `Xvfb`.
- **Computer Team.** A main agent, specialist subagents, follow-up memory, and a logs drawer. The desktop overlay can take a steer and stay open.
- **Human intervention.** Logins, 2FA, CAPTCHAs, and payment forms can pause the agent and hand the frame back to you.
- **Documents.** Built-in tools create, inspect, and edit `.pptx` and `.docx` files.

Computer use can move the mouse, type, and see the screen you grant it. Start on the virtual desktop when you can, watch the first sessions, and use Stop.

## How a coding run flows

```mermaid
flowchart LR
  A["Prompt or issue"] --> B["Master locks contracts and tests"]
  B --> C{"Approve plan"}
  C -->|Yes| D["Parallel worktrees"]
  D --> E["Checks and merge queue"]
  E --> F["Cross-model review"]
  F --> G["Diff, PR, or undo"]
  A -.-> H["Computer Team, opt-in"]
  H --> I["Your screen, or a virtual desktop"]
```

## CLI

| Command | What it does |
| --- | --- |
| `tm setup` / `tm doctor` | Detect provider CLIs, pick defaults, run preflight |
| `tm run ["prompt"]` | Plan, preview, approve, and build (`--mode auto`, `code`, or `agent`) |
| `tm ls` / `tm status [<id>]` | List runs, or inspect units, branch, tokens, and cost |
| `tm watch [<id>]` | Stream the live run, including approval |
| `tm approve` / `tm reject` | Approve a waiting plan, or reject it with a revised prompt |
| `tm note [<id>] "<text>"` | Steer `master`, `workers`, `reviewer`, `verifier`, or `page:<id>` |
| `tm diff [<id>]` | Show the run-branch diff |
| `tm pr [<id>]` / `tm undo [<id>]` | Open a GitHub PR, or revert a merged run |
| `tm config` / `tm issue` / `tm logo` | Roles, models, True RSI, or the emblem |
| `tm update [--check]` | Install a newer GitHub release in place |
| `tm serve .` | Start the Studio at `http://127.0.0.1:8737` |

`resume`, `cancel`, `logs`, `preview`, `providers`, and `report` are also there. See `taskmaster --help`.

## Providers and configuration

Install at least one of Claude Code, Codex, Grok Build, Antigravity, or OpenCode, then run `taskmaster setup` or open **Settings → Providers**.

OpenRouter talks to `https://openrouter.ai/api/v1` directly. Add a key on the Providers page. It is stored locally with mode `0600`.

Project settings live in `.taskmaster/config.json`. User defaults live in `~/.taskmaster/config.json`. `config.example.json` lists the fields.

- `--offline` or `TASKMASTER_OFFLINE=1` disables web search, fetch, and advisories.
- **Local computer use** in Settings is the opt-in for Computer access.
- `"prices"`, `TASKMASTER_PRICES`, or `--prices <file>` prices models that do not report a USD cost.

On Connect, or `Ctrl+K` then *Pair a phone*, mint a scoped token:

```bash
claude mcp add --transport http taskmaster http://127.0.0.1:8737/mcp --header "Authorization: Bearer <token>"
```

You can also add user MCP servers in Settings, and run `tm-flow mcp .` as a standalone retrieval server.

## Safety

- Coding workers run in isolated git worktrees behind a sandbox (`bubblewrap` on Linux, or the Codex sandbox). The merge queue only takes files a unit owns.
- Web fetches are framed as untrusted data. `--offline` cuts network access for that run.
- Computer access is off until you enable it. A virtual desktop keeps the agent on a separate display and Chrome profile. A host-screen session shows a frame and a Stop control, and can pause for login, 2FA, CAPTCHA, or payment.
- The coding sandbox is a permission boundary, not a promise that the rest of the machine is hidden. Treat Computer access, API keys, and paired devices as trusted-operator tools.

## Benchmarks

Single hidden-test runs. The caveats are in [docs/BENCHMARKS.md](docs/BENCHMARKS.md). Times and tokens move with the model.

| Task | Setup | Score | Time | Notes |
| --- | --- | ---: | ---: | --- |
| tinydb (hidden tests) | Taskmaster (Gemini workers, earlier build) | 24/24 | ~410s | ~125k uncached input. T3 Code 1,279s and native Antigravity 1,432s at the same score. |
| calcx (v2.0, offline, isolated) | Gemini, standard / Code Mode | 24/24 | 199s / 277s | Standard was faster than TB-15 (245s). Code Mode was slower than TB-15 (198s) after one imports-check repair. |
| calcx (v2.0, offline, isolated) | Grok Build, Code Mode | 24/24 | 599s | Down from 1,122s pre-2.0, with 38% less uncached input. |
| calcx (v2.0, offline, isolated) | Grok Build, standard | 24/24 | 867–1,086s | Slower than the pre-2.0 594s run. The extra time was model output, not Taskmaster idle. |

These figures are from the 2.0.0 and 2.0.2 calcx benches. Computer access, OpenRouter, and the later Studio work on main are not in that table.

## Develop

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run typecheck --prefix web && npm run build --prefix web
cd web && npm run e2e
```

CI installs Rust 1.93.1. Architecture is in [docs/GUIDE.md](docs/GUIDE.md), planned work in [docs/ROADMAP.md](docs/ROADMAP.md), and the release process in [docs/RELEASING.md](docs/RELEASING.md).

The site in `site/` is built with `npm run build --prefix site` (or `npm run build:offline` when GitHub should not be called). `node --test site/test.mjs` checks the page builder.

## License

MIT. See [LICENSE](LICENSE).

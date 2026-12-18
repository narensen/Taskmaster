# Changelog

What changed in each release, for the people who use Taskmaster. The section for a version is
also its GitHub release notes (`scripts/release-notes.sh` takes it from here).

## 3.0.0

### Bots

- Bots are the home screen. The bot cards are replaced by an activity directory with inline
  setup, bot portraits and an avatar picker, and a reactive rounded 3D T mascot that sleeps
  when idle and respects reduced motion.
- The built-in Taskmaster assistant is always present. Bot names are unique, and bots stay
  linked by a stable ID when renamed.
- Bot jobs run in the background: ask without interrupting a job, steer it while it runs, and
  follow its milestones. Progress for a bot is one timeline, and saved results moved out of the chat.
- Bots check the results of their actions. When a goal cannot be verified, the bot asks for
  help instead of reporting success, and the chat shows the completion check and recorded tool activity.
- Bot jobs pause on transient provider quota limits, with Resume and Switch provider actions.
- Approvals apply to one prompt at a time, and popup replies are scoped to the request that is waiting.
- Bot chat opens without a loading delay, with greetings, suggestions and welcome prompts per bot.

### Local chat and voice

- Everyday bot chat can run on a local Ollama model. Replies stream to the desktop and to
  paired phones, and paired phone conversations can be answered locally with bounded context.
- Chat routing is a setting: local only, local first with provider fallback, or always provider.
- Local-first voice assistant across the daemon, the relay, web and mobile, with optional
  wake word gating.
- PersonaPlex voice calls: a verified local worker, streaming audio over a direct connection or
  encrypted over Supabase Broadcast, and calls that continue on Android with the screen locked.

### Phone and devices

- A standalone phone web app (web/cloud) that signs in with a Supabase device session and
  sends commands through the relay to the daemon. The Android app shares the same interface.
- Pairing by scanning a one-time QR code that covers cloud and direct routes. Supabase
  activation is bound to the intended phone.
- Paired phones can list installed providers and models, follow progress updates, and download
  local file links.
- Devices puts pairing and revocation first, shows a live device count, and makes device
  selection, connection status and unpairing explicit on phones.
- Opt-in phone notifications: background bot and run outcomes go to Web Push and Expo devices.
- Project transfer between machines from Devices, with offline Git bundles or an explicit SSH
  transfer and verification. VMware guests can be paired, with a machine switch when the laptop goes offline.
- Tagged releases publish compatible Expo app updates when the Expo project is configured.

### Computer use and handoffs

- Computer handoffs are scoped to the owning bot conversation and shared across native and
  cloud chat. A phone can pause at the next desktop action, intervene, and return control.
- A Chrome extension bridge with synced computer controls, and incremental desktop previews
  over direct and relay connections.
- On Wayland, remote interaction requires permission and portal dialogs no longer open on their own.

### Drafts, Inbox, routines and connectors

- Inbox collects run decisions, pending bot requests across assistants, and recent watch scans,
  on desktop and on phones.
- Draft delivery is bound to the exact reviewed arguments, and stale connector edits are rejected
  before they can restore revoked access.
- Bot and specialist connector calls go through live grants and reviewed drafts. Custom MCP setup
  is validated and manual header values are vaulted. Legacy HTTP+SSE MCP transport is supported.
- Feed watches with previews of filtered matches, read-only MCP and HTML watch adapters,
  independent digests, and routine history.

### Integrations

- T3 Code connects through local OAuth and bots reach it over MCP. Remote sign-in is bound to
  paired phones, and access is approved from the phone Inbox.
- Scoped multi-repo runs and exact-target pull request publishing.
- OpenCode Go Flash workers with Pro escalation.
- A research workspace with an offline-first arXiv paper library and schedules, a local
  experiment runner, and a Swarm report dashboard.

### Runs and review

- Run progress heartbeats, diffstat summaries, and runtime checks scoped to the changed areas.
  Worker output is kept when a worktree's .git is repointed, and occupied worktrees are preserved.
- Inline clickable subagent links with dedicated run and bot subagent pages.
- RunView groups work summaries inline with the prose. Checkpoints are consolidated in Activity
  with retry, fork settings and confirmed restore.
- A local run performance report.

### Appearance

- Dark red accents over white and layered charcoal. A White Gold finish, and neutral Obsidian
  and Soft Slate palettes with live appearance previews.
- A fluid, interruptible mobile drawer gesture, and Settings and Inbox layouts that fit narrow screens.

### Performance

- Cached run logs, less daemon, mobile and relay polling, compressed assets and split web chunks.

### Fixes

- Fixed the desktop build errors that stopped the 2.2.0 desktop installers.
- Fixed a bot completion mutex deadlock.

## 2.2.0

### Studio

- A new monochrome Studio shell with a dual Home composer, a monochrome launch screen and a lighter boot.
- Bot Store with the Chad PA built in, per-bot chats, live SSE turns, webhook and watch triggers,
  and cloud sync. User memory and phone pairing.
- Kanban board, starter recipes, onboarding with no CLI required, and post-run summary reports with checks.
- Provider quota and credit percentages, borderless logo-first model dropdowns, and rich file
  viewers with inline annotations.
- Timed run snooze and unread state; watch wakeups.

### Agents

- Parallel child subagents with full live streaming and batch `delegate_tasks`, shown as nested
  cards in the run view.
- The planner reasons more and verifies symbols on existing codebases; models decide how to split
  Swarm work by volume.
- Agents can ask clarification questions, and Taskmaster prompts for terminal sudo passwords.

### Computer use, voice and meetings

- Computer use works across operating systems, the desktop overlay can steer a session, and
  computer tools work inside coding runs.
- Voice mode and the 3D Orb companion with tray controls.
- Live meetings over Jitsi or Meet with a virtual camera and saved transcripts.
- An ACP editor agent.

### Integrations

- MCP registry with presets, OAuth dynamic client registration, lazy tool search, sandboxed
  MCP App widgets, elicitation forms and rules sync.
- Linear and Jira trackers, and pull requests on more than one forge.
- Local LLM endpoints through OpenRouter.
- Owner sign-in, shared runs, and mobile and SDK clients.
- ARM installers (Apple silicon and Linux ARM).

### Performance

- Cached git status, ETag 304 responses, lazy hydration of panels and thoughts, less idle
  polling, and a host pressure banner.

## 2.1.0

### Computer access

- Opt-in local computer use (off by default in Settings → Local computer use): screen,
  cursor, keyboard, and window tools, plus a Computer workspace in the sidebar (`/computer`).
- A standalone Computer Team (a main agent plus specialist subagents), a conversational UI,
  a model picker, follow-up memory, and a structured logs drawer.
- **My Screen:** a visible sandbox with matte-black edge borders, a dedicated Taskmaster
  agent cursor, and a `● Taskmaster Running | Stop` pill. On GNOME Wayland this uses
  `xdg-desktop-portal` (`Screenshot` + `RemoteDesktop`); on X11 it uses `xdotool`, `scrot`,
  `wmctrl`, and `xclip`. Wayland also supports evdev OS keys such as Super/Win and Alt+Tab.
- **Virtual Computer:** an isolated 1920×1080 desktop (`Xvfb` + a lightweight window manager
  such as openbox, and a separate Chrome profile) that does not share your host display,
  with a Virtual / My Screen toggle.
- OCR-grounded `click_text` and `find_text` in a 0–1000 normalized coordinate space,
  `open_url`, batched `wait_after` / `capture_after` actions, and visual verification after
  steps. Logins, 2FA, CAPTCHAs, and payment forms can pause the agent
  (`request_human_intervention`) and switch the pill to `● Human Needed | Done`.

### Documents

- Built-in tools to create, inspect, and edit `.pptx` and `.docx` files, upload documents,
  show an inline preview, and run a `doc_build_script` flow.

### Providers and tools

- OpenRouter is a first-class harness: it talks to `https://openrouter.ai/api/v1` directly
  (no extra CLI), with a key on the Providers page, a live model catalog, a sensible
  `max_tokens` default and a retry when a 402 credit cap is hit, daemon-mediated web search,
  and forwarding of screenshot frames.
- User-configured MCP servers, plus built-in LSP, PR/CI, process, accessibility-browser,
  memory, git, HTTP, port, delegation, and `render_ui_preview` tools.
- The planner can submit a plan as structured JSON (`submit_plan`) or as prose with
  `<tm_plan>` tags, and can offer suggested role picks. `native_search` is set only when
  the harness actually has built-in search.

### Studio, CLI, and updates

- `tm update` / `tm update --check` installs a newer GitHub release in place (binaries and
  web assets). The same updater is available in Settings.
- New Run, Gallery, and Settings were restyled (including a sticky Settings bar). Live
  preview detects subfolder frontends and built SPAs. Delete run uses a Taskmaster confirm
  dialog rather than `window.confirm`.
- The README is rewritten with badges, Computer access, a honest install table, and a
  standard MIT `LICENSE` file.

### Fixes

- `taskmaster --version` still prints a `tm-daemon <version>` line, so the Linux release
  smoke test (which invokes the `taskmaster` symlink) can publish the server tarball.
- Claude OAuth expiry and ACP "Authentication required" are treated as auth limits.
- Wayland screenshots no longer go through X11 `scrot` (which captured black frames). A
  portal crash when RemoteDesktop and ScreenCast shared `persist_mode` is avoided.

## 2.0.2

### Standalone CLI

- A full `taskmaster` / `tm` CLI: `setup`, `doctor`, `run`, `ls`, `status`, `watch`, `resume`,
  `approve`, `reject`, `note`, `cancel`, `diff`, `undo`, `pr`, `config`, `logs`, `issue`, and
  `logo`, plus the existing `serve`, `preview`, `providers`, and `report` commands. Installers
  put both `taskmaster` and the `tm` alias on your PATH.
- True RSI: when Taskmaster or a harness hits a runtime error, it asks before drafting a
  secret-scrubbed GitHub issue (`tm issue`). It never files without explicit confirmation.

### Contextica

- `tm-flow` now has hybrid retrieval: BM25 over names, signatures, docs and paths, identifier
  subtokens, hashed character-trigram vectors, and graph centrality.
- New commands and MCP tools: `smart_context` (token-budgeted AST slices, callers, callees,
  types, and related tests), `impact` (blast radius and affected tests), and `taint`
  (static source-to-sink traces). `tm-flow mcp` serves them over stdio.
- Heuristic parsing covers 25+ languages beyond the Tree-sitter backends for Python,
  TypeScript/JavaScript, and Rust. A `context_bench` example is included.

### Studio

- Settings, New Run, the provider picker, Gallery, Skills, Connect, and the run views have
  been restyled (layout and color). Settings is grouped into Agents, Connection, Tools,
  Operations, Appearance, Alerts, and Keybindings.
- Live preview can restart against the current run branch, serve built SPAs with
  `index.html` fallback, and launch Next.js, dev/start/preview, or static sites. A release
  gate asks UI workers to verify the live preview and tests after their last edit.
- You can open a run's worktree, or a project file or folder, in the editor on this machine.

### Runtime

- When every repair tier is the same model, focused repairs keep going across distinct
  failures (for example build error, then runtime error) up to a cap, instead of stopping
  after repeating the same attempt.
- Node projects run standalone `*.test.js` / `*.test.mjs` files and scripts that do not need
  `node_modules`; dependencies are installed when they are required. Browser checks report
  broken images, blank pages, and failed subresources.

A `v2.0.1` tag was created on 29 Nov 2026 but never published, because CHANGELOG.md had no
section for 2.0.1. This 2.0.2 release includes those changes and everything added after that
tag.

## 2.0.0

### Code Mode

- Code Mode is on by default. Workers edit and test through `run_code`, using batched writes and
  targeted `test(paths)` / `testAffected` calls. Refused native tools get a clear redirect, and
  crashed or partial `run_code` edits can be recovered.
- `.flow` code intelligence: a deterministic repo graph, the `flow_query` tool and Code Mode
  `flow()`, unit maps in worker briefs, and a staleness gate that repairs itself.

### Brownfield

- Richer deterministic `.flow` packing, with a Codebase Atlas wired into the planner.
- A read-only, low-effort brownfield scope scout for larger repos (>= 25 source files,
  `scout.enabled` / `scout.min_files`). If it fails, planning falls back to deterministic packing.

### Web access

- Native web access is on by default (`provider: "native"`), with per-role search caps that are
  recorded in the ledger. Every fetch goes through the daemon's SSRF-guarded, cached and budgeted
  `web_fetch`.
- `--offline` / `TASKMASTER_OFFLINE=1` turn all web access off. Benchmarks and `tm-daemon eval`
  use it automatically.

### Faster runs

- Units whose dependencies are covered by locked contracts start right away. If one finishes
  first, it is held until those dependencies land, and then it is checked against them.
- A landed unit's files are live-synced only into the active units that depend on it, never into
  independent siblings.
- Existing Python venvs are reused (keyed on a dependency-only pyproject hash), and stdlib-only
  packages get an absolute import path.
- Leaner prompts, warm worker sessions reused across waves, Antigravity routing by effort level,
  and quota/429 detection that stops a run cleanly.

### Benchmarks

- On calcx with 2.0 (isolated, offline, single runs, all 24/24): with Gemini workers, standard
  mode took 199s (TB-15: 245s, but with 30% more input) and Code Mode took 277s (TB-15: 198s,
  slowed by one imports-check repair). With Grok Build workers, Code Mode took 599s (pre-2.0:
  1,122s, with 38% less input) and standard mode took 867–1,086s (pre-2.0: 594s). Details are in
  `docs/BENCHMARKS.md`.

## 0.1.8

### Run modes and turns

- Agent and Code run modes, one-agent follow-up turns, and a mode picker with Review in it once a
  run has finished.
- Per-run permission modes, and goals that keep a run going until they hold.
- Hidden turn checkpoints, with Edit-from-here rewind and optional file restore.
- A run's providers can be switched between turns, with a handoff to the next agent.
- One request can be raced across providers, compared side by side, and the one picked merged.
- The master can answer a worker's low-risk approval first (opt-in).
- A suggested next message after a turn and Ctrl/Cmd+S draft stash (Labs).

### Engine

- Release gate, red/green proof, Best-of-N races for hard units and contract mutation sanity
  checks are wired into the run engine.
- Provider rate-limit usage feeds Auto routing; interrupted worker sessions resume on restart, and
  idle warm sessions hibernate.
- Builders start in a holder that survives a daemon update and are picked up by the next daemon.
- `taskmaster.yaml` worktree setup, shared dirs, copied files and trust-by-hash approval.
- Design Mode preview, batched diff review, an agent status line and a `run_code` wait helper.

### Connect and devices

- A Connect page, one-time pairing links with QR codes, named revocable devices, `--lan`, an MCP
  server for outside agents, prompt links and a reconnect banner.
- Paired machines' runs show in the sidebar, each with its own reconnect and Needs you.
- The taskmaster skill for outside agents, served at `/skill.md`.
- Notifications from the web app when it is served over HTTPS, and opening the daemon to the
  local network from Connect.

### Faster and better looking

- A sleeker design, a faster home, run start and provider pickers.
- Smaller run-page bundle, fewer re-renders and less polling, with perf budgets.
- Per-run stream watchers, buffered transcript writers and an LRU transcript cache; cold-open
  transcripts load a recent window and tool bodies on demand.
- Search inside runs from Ctrl+K; a unified Needs-you state with unread tracking and queue-or-steer
  notes; Pin, Settle and Archive move to the daemon and finished runs settle on their own.

## 0.1.7

### Faster runs

- A unit the planner marks hard starts on the mid tier; an easy one builds at low effort.
- A page that merges while others still build has its own files type-checked and linted at once,
  and goes back to its worker straight away when they fail.
- `eslint --fix` and `ruff --fix` run before the checks, and what they fix is committed.
- A repair that fails exactly as the attempt before it goes up a tier at once.
- A test step that fails once and passes when run again is reported as flaky, and costs no repair.
- A long list of the same type error reaches a repair as three examples and a count.

### Better results

- Locked contract tests are every worker's acceptance check. When one fails, the units it imports
  repair their code; the master no longer rewrites the test.
- Errorography counts a check failure by its tool and code (`tsc TS2304`, `ruff F401`), and a fix
  found on a higher tier is handed to the model that kept making the mistake.
- A build or test step that is fixed becomes project memory every model is told on the next run.
- The model scorecard recommends a worker at 85% first pass over three units or more, and marks a
  model that needs a repair more often than not. A run that starts with such a worker says so.

### Control

- Undo takes a merged run back out of the project in one new commit, keeping later work. It is
  refused, with the reason, when the run's files were edited since.
- Cancel is graceful (finish what is running) or immediate, and a cancelled run can be resumed.
- A run can have a spending cap.
- The daemon log rotates at 8 MB.

### Also in this release

- Web access: daemon-mediated web search, an SSRF-safe fetch with pinned DNS, local docs, OSV
  advisories, native search passthrough, planner research, Web access settings and a per-run Web
  sources view.
- Operations panels, issue import, attachments, PR CI sync, and installing the daemon as a service
  from the web UI and `install.sh`.
- Compiled working memory, a codebase atlas, policy-as-code, a preflight doctor and the four-lens
  run studio.
- Repair playbooks, brief hashing, schema migrations and stratified auto-routing.
- Ops API routes, a CLI eval gate and a benchmark suite.

## 0.1.6

This release makes a run easier to follow while it streams, and gives the master a clearer picture
of the workers it hands work to.

### A run view you can read at a glance

- A headline at the top of a run says what it is doing now, or how it finished.
- The master and each worker show one line about their current step and a short glimpse of their
  reasoning, instead of a wall of raw output.
- Click an agent's headline to open its activity: the files it changed, the files it read, the
  commands it ran and its last error. Raw output stays folded until you ask for it.
- The master's card carries the plan's overview and the workers it delegated to, split units
  included. Inspect on any of them jumps straight to that worker's activity.
- Streamed entries are drawn on the next display frame, at most once a frame, and bursts of
  updates share one reload, so long runs stay smooth.
- The daemon wakes a run's live stream the moment a new entry arrives, instead of on a timer.
- Long run lists are drawn a screenful at a time, and only a run's clock ticks in the sidebar.
- Refreshed styles for the run view in both the dark and light themes, checked for 4.5:1 contrast.

### Planning and delegation

- The master is told how many parallel workers it has and which harness and model they use.
- A plan now has a one-paragraph summary, and every unit and part can carry its own context:
  interfaces, symbols, conventions and where its siblings' files are. Each worker's brief includes
  the summary, its context and the globs the other workers own.
- A run can split work across up to 16 units, instead of 4.
- Planners may write `workers` as well as `units` or `parts`.

### Fewer runs cut short

- Agents have no time limit by default (Settings can still set one).
- Thinking models get longer before a quiet stream counts as stalled: five minutes for small briefs
  and ten for larger ones.
- The planner has up to five minutes, and more tool calls, before it is asked to commit to a plan.

### Packaging

- The release check for the Linux package no longer fails after the upload has finished.

## 0.1.5

This release is about making the orchestration pay for itself. Workers test their own work, verify
cannot pass a failure, plans fit projects that are not websites, and a run is built a phase at a
time.

### Workers run their tests

- A builder gets a shell inside a sandbox, so it can run its tests, install what they need and
  update a lockfile.
- The sandbox is bubblewrap for Claude Code, Antigravity, Grok and OpenCode, and Codex's own sandbox
  for Codex.
- The whole machine is read-only to the builder except its worktree, its own scratch folder and the
  run's package caches.
- Fetch tools reach only PyPI, npm and crates.io.
- Both are switches in Settings, under Worker sandbox, and on by default.
- Where bubblewrap cannot run, workers have no shell, and the run log says so once.
- Each worker's brief ends with a short list to work down, which ends with running the tests.

### Verify really verifies

- Python tests are found from a `tests/` folder or `test_*.py` files; no config file is needed.
- Tests run through the project's own runner (poetry, uv or hatch), or else pip.
- They run in a fresh environment the run builds for itself, with the dev or test extras
  installed. A venv the daemon was started from no longer leaks in.
- A failure that names no file a unit owns goes to the master with its output.
- If it still fails, the run fails: it exits 1, and its branch is kept and not merged.
- A project whose tests could not run at all says `verify: nothing ran` and fails.

### Plans for libraries, tools, servers and migrations

- A plan names its kind: web, library, cli, server or migration.
- Only units a browser shows have routes, a design system and browser checks.
- Contracts are interfaces only, never a file a unit has to write.
- The rules the planner is shown are the rules its plan is checked against.
- A field with one sensible fix is corrected in place. A rejected plan is repaired by a short call
  instead of being planned again from nothing.

### Phased runs and PROJECT.md

- A bigger job is sketched first, in 2-6 phases, and only the first is planned in detail.
- Each phase builds, passes the project's tests and is recorded in `PROJECT.md`, with a checkpoint,
  before the next one joins.
- The next phase is planned while the current one builds.
- The run view shows the phases under the master, each with its state.

### Repairs that know what went wrong

- A repair carries the failing output, the calls that were refused and what the last attempt said.
- It goes back to the agent that built the unit, in the same session, so that agent keeps its context
  and the provider's cache.
- An attempt that needed a shell or the network it did not have is not retried.
- When every tier is the same model, there is no escalation ladder: two focused repairs, then a clear
  failure.

### Code Mode

- Every worker and every repair gets `run_code`.
- Scripts gain `test()`, which runs the project's tests in the sandbox and names the failures, and
  `readMany()`.
- Script time limits are settings.
- With Code Mode on, a Claude Code worker writes, runs and tests only through `run_code`.
- Code Mode is still off by default until benchmarks show it ahead.

### Costs, estimates and reports

- **Prices:** a price the provider reports is used; otherwise calls are priced from a price table in
  the settings file (Grok's prices are built in).
- **No fake zero:** a run with no prices says "unpriced", never `$0.00`.
- **Estimates:** sized to the plan, with cache reads counted apart.
- **`tm-daemon report`:** prints a run's stage table: planning, each unit, verify, idle and total
  time, the planning share, tokens, the cache-hit ratio, the cost, and tool and `run_code` calls.
  `--append bench/results.jsonl` collects it for benchmarks.
- **Ledger rows:** each names its agent, so the parts of a split unit are counted apart.
- **Transcripts:** they keep each brief whole, and each streamed message is one line.
- **Silent agents:** an agent that sends nothing for two minutes gets a line in the log.

### Limits and providers

- A provider that asks for payment (HTTP 402, "usage balance exhausted") is a typed limit like a
  quota or a sign-in: one sentence, with Switch and Retry in the app.
- The run is kept where it stopped. The command line exits 3, and the same command resumes it.
- `--timeout 0` means no time limit for an agent call.
- Units of a non-web plan are named `unit:` everywhere instead of `page:`.
- The OpenCode harness works end to end with a free model. A builder that kept its session open used
  to hang after its first turn.

### A smoother app

The run view no longer redraws its whole transcript for every streamed token. Measured with four
workers streaming at 4x CPU slowdown (a typical laptop):

| | 0.1.4 | 0.1.5 |
|---|---|---|
| Frame rate | 30.5 fps | 57.8 fps |
| Long tasks over 50 ms (in 15 s) | 72 | 0 |
| Main thread busy (of 15 s) | 13.4 s | 7.4 s |
| Memory growth (per 15 s) | 37 MB | 4.5 MB |
| First-load JavaScript (gzip) | 273 KB | 228 KB |
| Time to interactive, unthrottled | 206 ms | 149 ms |

Every screen but the gallery now loads when first opened and is fetched in the background once the
app is idle.

### Under the hood

- The version is kept in one place and checked in CI. Released binaries report their real version,
  not 0.1.0.

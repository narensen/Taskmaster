<div align="center">

# Taskmaster

**Bots that live on your computer and get things done, each on an island of its own.**<br />
Talk to them, give them work, make them promise to do it again. They run on the AI subscriptions and local models you already have, and ask before anything is paid, deleted or sent. For code, the same app runs a whole team of agents in parallel.

[![CI](https://github.com/narensen/Taskmaster/actions/workflows/ci.yml/badge.svg)](https://github.com/narensen/Taskmaster/actions/workflows/ci.yml)
[![Latest Release](https://img.shields.io/github/v/release/narensen/Taskmaster?display_name=tag&style=flat&color=1f1f1f&labelColor=0a0a0a)](https://github.com/narensen/Taskmaster/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-1f1f1f.svg?style=flat&labelColor=0a0a0a)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.93.1%20%C2%B7%202024%20edition-1f1f1f.svg?style=flat&labelColor=0a0a0a)](Cargo.toml)

[Meet the bots](#meet-the-bots) · [What is different](#what-is-different) · [Phone](#on-your-phone) · [Quickstart](#quickstart) · [Coding runs](#coding-runs) · [Architecture](#architecture) · [Benchmarks](#benchmarks) · [Guarantees & limits](#core-guarantees--known-limits) · [Install](docs/SURFACES.md#install) · [Guide](docs/GUIDE.md)

<img src=".github/readme/islands.webp" width="100%" alt="Flying between the bots' floating islands at night: out to all six, then to a green dinosaur, a blue star and back to the orange Taskmaster robot and its conversation" />

</div>

## Meet the bots

Every bot is a small character with a colour, a desk and an island. You look at the island and talk to the bot on the sheet of paper beside it.

<picture>
  <source media="(prefers-color-scheme: light)" srcset=".github/readme/room-light.webp" />
  <img src=".github/readme/room-dark.webp" width="100%" alt="The Taskmaster bot on its island, beside a conversation where it promises a brief every Friday and keeps a lesson for next time" />
</picture>

The island is not decoration. It only shows what is true:

| You see | It means |
| --- | --- |
| The bot at its desk, screen lit | It is working |
| A turning exclamation mark | It needs you |
| Closed eyes | It is asleep or stopped |
| Lanterns along the edge | Today's jobs: lit when done, pale when promised, red when failed |
| The sun or the moon | The time of day |

All of it is also there in words, for screen readers and for anyone who turns the 3D off.

**Taskmaster** is always there. Add others with **+**: say in a sentence what the bot is for, then pick its shape and colour. Right-click a bot in the list for its settings, or to **give it to a friend** as a link. The friend presses **+** and pastes it. Your chats, memory and sign-ins are not in the link.

The first time you open it, Taskmaster looks at your Downloads folder and offers to sort it. That needs no account and no AI, and one press puts every file back.

### What to use them for

| Say | What happens |
| --- | --- |
| *"Compare these three venues and draft a visit request."* | It reads the sites, answers in the chat, and the request waits for your OK. |
| *"Every Friday, turn the week's notes into a one-page brief."* | It becomes a promise, kept on schedule and listed under **Promises**. |
| *"Tell me when Sam replies."* | It looks again quietly and says nothing until there is something to say. |
| *"Rename these scans by date and put them in Invoices."* | It works on your files, then checks that the result is really there. |
| *"Fix the failing build in this project."* | It starts a [coding run](#coding-runs) or hands the work to T3 Code, and reports back. |

## What is different

- **Your engines, one picked for each bot.** Claude Code, Codex, Grok Build, Antigravity, OpenCode, OpenRouter, or local models through Ollama, LM Studio and vLLM. Give a bot a backup for when its engine reaches a limit. A local bot stays local unless you choose a cloud backup.
- **A computer of its own.** On Linux a bot can work on a separate virtual desktop with its own browser, while you keep using your screen. You can watch its window live. This is off until you turn on computer use.
- **The yes is in the code, not in the prompt.** Paying and deleting always ask. Sending asks unless you dictated or were already shown those words. The check sits at the button itself, whichever way the bot tries to press it.
- **Your own screen too, if you ask.** On GNOME a bot can use the screen in front of you. **Settings → Advanced → Your screen** has a switch that skips GNOME's permission question. Paying and deleting still ask.
- **"Done" is checked.** What a job touched is looked at again without asking a model, and marked confirmed, missing or unclear.
- **History, with Undo.** Everything the bots did, with the files each job changed. Put back one file or a whole job, for 30 days. A file you changed since stays as it is. What a command changed cannot be undone, and the page says so.
- **Show it once.** Do something the way you always do and the bot writes down the steps. You read and correct them, then it does the job for you, also with other values. It sees the names of buttons and fields, takes no pictures, and never reads passwords.
- **Measured, not promised.** 50 everyday jobs on throwaway files and a test website, each judged by what is really there afterwards: **49 of 50** on 29 December 2026 with Antigravity, half of them in under 21 seconds. The jobs and how to run them are in [bench/](bench/README.md).
- **It learns from corrections.** Say it once and the bot keeps it for next time. The lesson is shown where it was learned, with **Forget** beside it.
- **A memory as big as you allow.** The bot asks where to keep it, a folder or another drive, and how much space it may take. From then on every chat, finished job and the documents you choose can be found again, by their words and by what they mean. A question gets a few passages with their source and date, not the whole pile, and when nothing is there the bot says so. It works with every engine, the file stays on your disk, and passwords are not kept. You can search it yourself, delete anything in it, or have it forget everything. Asked 470 questions, each over about 9,700 real chats, it had the right chat among its ten passages **93%** of the time, in about a tenth of a second and with about 2,500 tokens instead of 15 million. How that was measured is in [bench/memory](bench/memory/README.md).
- **Work you can repeat.** Finished work offers **Do it again** and **Make it a routine**.
- **Talk that stays open.** Speak over a bot to stop its voice. Keep talking while it works: it answers, passes it on to the job, or does it next. Speech is turned into text on your computer.
- **AFK Mode.** Press the moon in a chat, give a goal and leave. The bot decides for itself, writes to you on the way, checks at the end whether the goal holds, and goes on if it does not. It only stops for a payment, a secret, or something you told it to ask about. Afterwards the chat lists what it went ahead with.
- **It picks up again.** Jobs interrupted by a restart, a limit or a closed lid continue or say plainly what happened. If something may already have been sent, it is not sent twice.
- **Bots write first, within limits.** A morning catch-up, reminders and follow-ups, with quiet hours that you set.

<p align="center">
  <img src=".github/readme/talk.webp" width="82%" alt="Talk: the bot listens while it drafts a document, and answers 'I'll do that next, right after this.'" />
</p>

## On your phone

<p align="center">
  <img src=".github/readme/phone-home.webp" width="31%" alt="Phone: the bot's island above the list of bots" />
  <img src=".github/readme/phone-chat.webp" width="31%" alt="Phone: a chat comparing hotels, with Do it again and Make it a routine" />
  <img src=".github/readme/phone-inbox.webp" width="31%" alt="Phone: the inbox, where a bot asks before it runs a migration" />
</p>

The Android app has the same bots, chats, Talk and approvals. Share a link, text or a photo to a bot from any app. Notifications come straight from your computer when a bot needs you, is done, or has something to say, and a question can be answered from the notification. Switch on **Bots may call me** and a bot with a question rings your phone: pick up, talk it over, decide. You talk and it works at the same time: ask for something and it starts, keeps chatting, and tells you when it’s done. Talk is the same call the other way round, and goes on with the screen off. A payment, sign-in or password is never settled in a call. Built with your own key, the app gets its updates from your computer, on Wi-Fi or mobile data.

To put the app on a phone, open **Settings → Devices → Get the Android app** and scan the code with the phone's camera: your computer hands out the app, and the same page connects it. This needs an app built with `scripts/android.sh` and a phone on the same Wi-Fi or Tailscale.

Turn on **Settings → Devices → Reach this computer from anywhere** and scan the code once. The phone then finds your computer by its key, over an encrypted [iroh](https://iroh.computer) connection:

- **Same Wi-Fi:** straight across, with nothing in between.
- **Far away:** straight when the networks allow it, else through a relay that cannot read it.
- **Your computer does the work,** so it has to be on and awake. Wi-Fi, Tailscale and your own Supabase project also still work.

The APK is in the [latest release](https://github.com/narensen/Taskmaster/releases/latest). To build it yourself, see [mobile/README.md](mobile/README.md).

---

## Quickstart

```bash
# Linux x86_64 / aarch64: installs taskmaster, tm, tm-daemon, tm-review, tm-flow and the web app
curl -fsSL https://raw.githubusercontent.com/narensen/Taskmaster/main/scripts/install-online.sh | sh
taskmaster setup && taskmaster doctor      # detect provider CLIs, check git and the sandbox
taskmaster serve .                          # web app at http://127.0.0.1:8737
taskmaster run "Add dark mode and a command palette, then wire tests"   # plan, approve, build
```

Building from source, desktop installers and the phone app are in [docs/SURFACES.md#install](docs/SURFACES.md#install).

## Code

**Code** in the side bar is for working on a project with one agent, message after message, on the engine you already pay for.

- **A thread for each piece of work,** in the project itself or on a branch of its own. Several can work at once, each with its own terminal. A thread nobody is looking at calls you over, on the desktop and on the phone, when it is done or needs a yes.
- **A way back from every message.** Each message shows the files it changed, line by line. Go back to before any message, and undo that too. A file you changed yourself since then is left alone.
- **It is told where to look.** While you type, Taskmaster shows the files your words are likely about, found on your computer by `.flow` without a model, and the agent starts with that list.
- **Plan, build, or ask first.** Let it only write a plan and press **Build it**, let it work inside the project, or have it ask before each command.
- **Send the next message any time.** It waits its turn, or press **Send now**. Change the engine in the middle of a thread and the new one hears what was said.
- **Down to the pull request.** Commit only what the thread changed, take in the newest work, merge, or open a pull request.
- **A limit is said plainly,** with its reset time and a button to go on with another engine.

## Coding runs

For code, Taskmaster plans first, then builds with agents from several providers in parallel, each in its own git worktree behind an OS sandbox. Shared contracts are committed before any worker starts, edits outside a worker's own files are dropped at merge, and a crashed run is rebuilt from its event log. Open it with Ctrl+K, **Studio**, or from the command line.

- **Plans:** contracts and acceptance tests are committed before workers start. A plan may split into 2–16 units (`MAX_UNITS = 16`); concurrency is set by `--parallel` (default 4).
- **Repairs:** a failing unit gets two repairs per tier (worker, mid, master) before it fails. Review runs for at most two rounds, and the verifier is a different harness from the reviewer.
- **Checks:** the project's own typecheck, lint, build and test commands run before a run is called done; a project whose tests could not run fails with `verify: nothing ran`.
- **Multi-repo runs:** one run can span several repositories, each with its own worktree, pinned base commit, checks and publish target.
- **Providers:** Claude Code, Codex, Grok Build, Antigravity (ACP), OpenCode, OpenRouter, and the built-in Native Agent. `--worker auto` routes from the local scorecard.

## Architecture

```text
 CLI (taskmaster / tm)   web app   desktop (Tauri)   phone / cloud web   TUI   MCP clients
        └──────────────────── HTTP + SSE, 127.0.0.1:8737 ────────────────────┘
                                        │
                                   tm-daemon
        ┌───────────────┬───────────────┼────────────────┬──────────────────┐
        ▼               ▼               ▼                ▼                  ▼
  tm-core          tm-harness       tm-verify        tm-flow          .taskmaster/runs/<id>/
  run state        provider         owned-glob       .flow code       events.jsonl (replay)
  machine,         adapters +       checks,          graph,           inflight.json (crash
  plan rules,      bwrap /          import graph     impact, taint    recovery), ledger.jsonl
  ledger           Seatbelt

  prompt ─► plan ─► approve ─► lock contracts ─► build (≤16 units, own worktrees)
                                                     │
                                                     ▼
                              merge owned files ─► review ─► verify ─► merge to base / Undo
```

The daemon also hosts the assistant bots, Inbox approvals, watches, connectors, voice and the phone connection. Those surfaces are described in [docs/SURFACES.md](docs/SURFACES.md).

Source files worth reading first:

| File | What it implements |
| --- | --- |
| [`crates/tm-core/src/run.rs`](crates/tm-core/src/run.rs) | The run state machine (`Planning → AwaitingApproval → Building → Reviewing → Verifying → Done/Failed`), replayed from events, and the scheduler that fills waves up to `max_parallel`. |
| [`crates/tm-harness/src/sandbox.rs`](crates/tm-harness/src/sandbox.rs) | bubblewrap arguments (Linux) and Seatbelt profiles (macOS) that mount the filesystem read-only and make only the worktree, scratch and caches writable. |
| [`crates/tm-daemon/src/engine.rs`](crates/tm-daemon/src/engine.rs) | The executor: spawns workers, merges each unit, refuses symlinks and locked-contract edits, and drops stray files outside the unit's owned glob. |
| [`crates/tm-daemon/src/merge_queue.rs`](crates/tm-daemon/src/merge_queue.rs) | Serializes merges per project; if the base moved, it merges into a temporary worktree, runs the checks on the combined tree, and leaves the base untouched on failure. |
| [`crates/tm-daemon/src/resume.rs`](crates/tm-daemon/src/resume.rs) | Crash recovery: reconciles the `inflight.json` commands with the phase rebuilt from the event log and re-derives missing commands. |
| [`crates/tm-flow/src/query.rs`](crates/tm-flow/src/query.rs) | Queries over the `.flow` graph: hybrid search, token-budgeted context, reverse impact and static taint. |

| Crate / directory | Role |
| --- | --- |
| [`crates/tm-core`](crates/tm-core) | I/O-free domain logic: run state machine, plan rules, event schema, token ledger and scorecard, session tree |
| [`crates/tm-daemon`](crates/tm-daemon) | Executor, merge queue, resume, HTTP/SSE API, bots, Inbox, watches, connectors, relay, computer access |
| [`crates/tm-harness`](crates/tm-harness) | Provider adapters and the bubblewrap / Seatbelt sandboxes |
| [`crates/tm-verify`](crates/tm-verify) | Owned-glob ownership and the import graph |
| [`crates/tm-flow`](crates/tm-flow) | `.flow` code graph and `tm-flow mcp` |
| [`crates/tm-review`](crates/tm-review) | Cross-model diff and PR reviewer, usable in CI |
| [`crates/tm-dictionary`](crates/tm-dictionary), [`tm-token`](crates/tm-token), [`tm-commons`](crates/tm-commons), [`tm-tui`](crates/tm-tui), [`tm-launcher`](crates/tm-launcher) | Dictionary store and MCP router, Ed25519 sign-in tokens, Commons service, terminal UI, daemon sidecar launcher |
| [`web/`](web/), [`web/cloud/`](web/cloud/), [`desktop/`](desktop/), [`mobile/`](mobile/), [`extension/`](extension/), [`sdk/`](sdk/) | React 19 web app, static phone web app, Tauri v2 desktop shell, Expo app, Chrome extension, TypeScript client |

More detail, including the storage layout and sandbox mount rules, is in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Benchmarks

tinydb greenfield, one prompt, scored by a hidden 24-check grader. Every row is a single run.

| Setup | Build | Score | Wall time | Uncached input |
| --- | --- | ---: | ---: | ---: |
| Taskmaster, standard mode | n8 (pre-2.0) | 24/24 | 410.3 s | 125,174 |
| Taskmaster, Code Mode | n8 (pre-2.0) | 24/24 | 409.6 s | 125,859 |
| T3 Code (`gemini-4-neon`) | n1 baseline | 24/24 | 1,279.0 s | 766,109 |
| Antigravity alone (`gemini-4-neon-high`) | n1 baseline | 24/24 | 1,432.0 s | 109,684 |

- **Baseline:** T3 Code and Antigravity alone, same frozen prompt. Taskmaster roles: planner, reviewer and verifier on `gemini-4-neon-high`; workers requested as `gemini-4-hydrogen-high`.
- **Version:** the n8 development build, identified in [docs/BENCHMARKS.md](docs/BENCHMARKS.md) by binary sha256, not by a git commit. No tinydb run of 3.0.0 is recorded.
- **Hardware:** not recorded in the repository.
- **Reproduce:** not possible from this repository. The prompt, grader and raw metrics are listed in [docs/BENCHMARKS.md](docs/BENCHMARKS.md#sources) as paths on the machine that ran them, and are not committed.
- **Limitation:** one run per cell, and these runs predate filesystem isolation of the grader. A 24/24 does not prove the grader was unseen. Taskmaster used more uncached input than Antigravity alone.

[docs/BENCHMARKS.md](docs/BENCHMARKS.md) also has tinydb brownfield, the TB-15 suite and calcx on 2.0 (`e999251`). [bench/README.md](bench/README.md) records tipjar, where one agent was faster than Taskmaster on a two-page static site.

## Core Guarantees & Known Limits

- **Worker confinement (Linux/macOS):** ACP workers (Antigravity, Grok Build, OpenCode) run under bubblewrap on Linux or Seatbelt on macOS, with a read-only filesystem outside the worktree, scratch and caches; Codex uses its own sandbox. Claude Code is confined only when bubblewrap is usable. A worker whose harness is not confined gets no shell, and the run log says so once.
- **Owned files:** at merge, files a unit changed outside its `owned_glob` are dropped and logged as `stray_files_ignored`. Edits to locked contracts, writes denied by policy, symlinks, and a file changed by two parallel workers fail the merge instead.
- **Concurrent runs:** the merge queue re-checks a run against a base branch that moved and refuses the merge if the combined tree fails, so two runs that pass alone but break together do not both land.
- **Crash recovery:** run state is replayed from `events.jsonl`, and in-flight commands are recovered from `inflight.json` or derived from the phase. Interrupted runs resume with `taskmaster resume` or `serve --auto-resume`.
- **Outbound actions:** sending a draft requires the reviewed payload to equal the stored draft (`Review the current draft before sending.`). Daemon fetches are HTTPS-only and refused when the host resolves to a private or local address.
- **Limits:** Taskmaster's own OS sandbox is bubblewrap (Linux) or Seatbelt (macOS); neither exists on Windows, where Claude Code runs unconfined. Codex relies on its own `--sandbox`. Desktop input from the phone needs a direct connection, and physical-device input and a deployed Supabase relay still need live verification. The benchmark suite is small, single-run and custom; there is no public-benchmark (SWE-bench, Terminal-Bench) result.
- **Windows:** the app needs Git for Windows; its `sh` runs project commands. A bot works on your own screen and in your browser there, because the separate hidden computer for each bot is Linux only.

## CLI

| Command | Purpose |
| --- | --- |
| `taskmaster setup` / `doctor` | Detect provider CLIs and defaults; preflight checks |
| `taskmaster run ["prompt"]` | Plan, approve and build (`--mode auto\|code\|agent`, `--parallel <n>`, `--offline`) |
| `taskmaster ls` / `status [<id>]` / `watch [<id>]` | List runs, inspect one, stream events and approve plans inline |
| `taskmaster resume` / `approve` / `reject` / `cancel` | Continue or decide a run |
| `taskmaster diff` / `pr` / `undo` | Scoped run diff, open a pull request, revert a merged run |
| `taskmaster serve .` | Web app and API on `127.0.0.1:8737` (`--lan`, `--tailscale`, `--auto-resume`, `--offline`) |
| `taskmaster update [--check]` | Update binaries and web bundle from GitHub Releases |
| `tm-flow build\|search\|impact\|taint\|mcp <dir>` | `.flow` code graph CLI and stdio MCP server |

The full list is in `taskmaster --help` and [docs/SURFACES.md#cli--terminal-ui](docs/SURFACES.md#cli--terminal-ui). `tm-tui` is built from source with `cargo build -p tm-tui`; it is not in the Linux release tarball.

## Configuration & Safety

- Project settings live in `.taskmaster/config.json`, user defaults in `~/.taskmaster/config.json` ([config.example.json](config.example.json)). Secrets and host tokens stay in the OS keychain or mode-`0600` files. Telemetry is off unless enabled.
- `--offline` or `TASKMASTER_OFFLINE=1` disables web search, fetch and advisory lookups.
- Computer access is off until **Local computer use** is enabled in Settings.
- The server binds `127.0.0.1` by default. With `--lan`, a pairing code or link is what keeps other devices out. **Reach this computer from anywhere** is off by default; a stranger who finds the address can only offer a one-time pairing code.

## Develop

```bash
# Rust checks and unit tests (CI pins Rust 1.93.1)
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Web app typecheck, bundle build, and Playwright E2E
npm run typecheck --prefix web && npm run build --prefix web
cargo build -p tm-daemon --bins --example ui_fixture
cd web && npm run e2e

# Static phone web app, and the website
npm run build:cloud --prefix web && npm run test:cloud --prefix web
npm test --prefix site && npm run build:offline --prefix site
```

More: [Architecture](docs/ARCHITECTURE.md) · [Guide](docs/GUIDE.md) · [Benchmarks](docs/BENCHMARKS.md) · [Bots and clients](docs/SURFACES.md) · [Releasing](docs/RELEASING.md) · [Changelog](CHANGELOG.md)

## License

MIT — see [LICENSE](LICENSE).

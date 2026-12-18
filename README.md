<div align="center">

# Taskmaster

**Taskmaster runs coding agents from several providers in parallel, each in its own git worktree behind an OS sandbox.**<br />
A plan's shared contracts are committed before any worker starts, a worker's edits outside its owned files are dropped at merge, and the run state is rebuilt from an append-only event log after a crash.

[![CI](https://github.com/narensen/Taskmaster/actions/workflows/ci.yml/badge.svg)](https://github.com/narensen/Taskmaster/actions/workflows/ci.yml)
[![Latest Release](https://img.shields.io/github/v/release/narensen/Taskmaster?display_name=tag&style=flat&color=1f1f1f&labelColor=0a0a0a)](https://github.com/narensen/Taskmaster/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-1f1f1f.svg?style=flat&labelColor=0a0a0a)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.93.1%20%C2%B7%202024%20edition-1f1f1f.svg?style=flat&labelColor=0a0a0a)](Cargo.toml)

[Architecture](#architecture) · [Benchmarks](#benchmarks) · [Quickstart](#quickstart) · [Guarantees & limits](#core-guarantees--known-limits) · [Bots and clients](docs/SURFACES.md) · [Install](docs/SURFACES.md#install) · [Guide](docs/GUIDE.md)

</div>

---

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

The daemon also hosts the assistant bots, Inbox approvals, watches, connectors, voice and the phone relay. Those surfaces are described in [docs/SURFACES.md](docs/SURFACES.md).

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

## Quickstart

```bash
# Linux x86_64 / aarch64: installs taskmaster, tm, tm-daemon, tm-review, tm-flow and the web app
curl -fsSL https://raw.githubusercontent.com/narensen/Taskmaster/main/scripts/install-online.sh | sh
taskmaster setup && taskmaster doctor      # detect provider CLIs, check git and the sandbox
taskmaster serve .                          # web app at http://127.0.0.1:8737
taskmaster run "Add dark mode and a command palette, then wire tests"   # plan, approve, build
```

Building from source, desktop installers and the phone app are in [docs/SURFACES.md#install](docs/SURFACES.md#install).

## Core Guarantees & Known Limits

- **Worker confinement (Linux/macOS):** ACP workers (Antigravity, Grok Build, OpenCode) run under bubblewrap on Linux or Seatbelt on macOS, with a read-only filesystem outside the worktree, scratch and caches; Codex uses its own sandbox. Claude Code is confined only when bubblewrap is usable. A worker whose harness is not confined gets no shell, and the run log says so once.
- **Owned files:** at merge, files a unit changed outside its `owned_glob` are dropped and logged as `stray_files_ignored`. Edits to locked contracts, writes denied by policy, symlinks, and a file changed by two parallel workers fail the merge instead.
- **Concurrent runs:** the merge queue re-checks a run against a base branch that moved and refuses the merge if the combined tree fails, so two runs that pass alone but break together do not both land.
- **Crash recovery:** run state is replayed from `events.jsonl`, and in-flight commands are recovered from `inflight.json` or derived from the phase. Interrupted runs resume with `taskmaster resume` or `serve --auto-resume`.
- **Outbound actions:** sending a draft requires the reviewed payload to equal the stored draft (`Review the current draft before sending.`). Daemon fetches are HTTPS-only and refused when the host resolves to a private or local address.
- **Limits:** Taskmaster's own OS sandbox is bubblewrap (Linux) or Seatbelt (macOS); neither exists on Windows, where Claude Code runs unconfined. Codex relies on its own `--sandbox`. Desktop input from the phone needs a direct connection, and physical-device input and a deployed Supabase relay still need live verification. The benchmark suite is small, single-run and custom; there is no public-benchmark (SWE-bench, Terminal-Bench) result.

## Coding runs

- **Plans:** contracts and acceptance tests are committed before workers start. A plan may split into 2–16 units (`MAX_UNITS = 16`); concurrency is set by `--parallel` (default 4).
- **Repairs:** a failing unit gets two repairs per tier (worker, mid, master) before it fails. Review runs for at most two rounds, and the verifier is a different harness from the reviewer.
- **Checks:** the project's own typecheck, lint, build and test commands run before a run is called done; a project whose tests could not run fails with `verify: nothing ran`.
- **Multi-repo runs:** one run can span several repositories, each with its own worktree, pinned base commit, checks and publish target.
- **Providers:** Claude Code, Codex, Grok Build, Antigravity (ACP), OpenCode, OpenRouter, and the built-in Native Agent. `--worker auto` routes from the local scorecard.

## Bots and clients

The same daemon runs assistant bots, an Inbox where drafts wait for approval, scheduled watches, MCP connectors, local Ollama chat, voice, the Chrome extension, and phone clients over Wi-Fi, Tailscale or a Supabase relay. Screenshots, themes (Dark with Obsidian or Soft Slate, Light, White Gold) and setup are in [docs/SURFACES.md](docs/SURFACES.md).

<p align="center">
  <img src=".github/readme/hero.gif" width="100%" alt="Animated banner: orbital rings circle the Taskmaster emblem while a typed line cycles through chat, voice, feed watches, draft review and coding runs" />
</p>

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
- The server binds `127.0.0.1` by default. With `--lan`, a pairing code or link is what keeps other devices out.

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

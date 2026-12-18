# Taskmaster architecture

Taskmaster is a Rust 2024 workspace. One local daemon (`tm-daemon`, also installed as `taskmaster` and `tm`) owns run state, git worktrees, provider processes and approvals. The CLI, the web app, the Tauri desktop shell, the phone clients, the TUI and MCP clients are all clients of its HTTP/SSE API on `127.0.0.1:8737`.

## Dataflow of a coding run

```text
prompt / plan file / issue
   │
   ▼
plan (master harness)  ──► plan checks: owned globs disjoint, contracts bounded, units ≤ 16
   │
   ▼
approval (AwaitingApproval; without --yes the CLI prints the plan and exits)
   │
   ▼
lock contracts: shared interfaces and acceptance tests committed on taskmaster/<run id>
   │
   ▼
build: each unit in its own git worktree, worker process inside bwrap / Seatbelt / Codex sandbox
   │        workers ◄── tm-flow context, warm LSP diagnostics, sandboxed run_code
   ▼
unit merge: owned-glob check → drop strays; refuse locked contracts, policy-denied paths, symlinks,
            and files changed by two parallel workers
   │
   ▼
review (reviewer) ─► verify findings (different harness) ─► project checks (tsc, clippy, ruff, tests, browser)
   │
   ▼
merge queue: serialized per project; re-check on moved base ─► base branch, or keep run branch on failure
```

Run phases are `Planning`, `AwaitingApproval`, `Building`, `Reviewing`, `Verifying`, `Done` and `Failed` ([`crates/tm-core/src/run.rs`](../crates/tm-core/src/run.rs)).

## Storage and crash recovery

State lives under `.taskmaster/` in the project, behind the `Store` trait ([`crates/tm-daemon/src/store.rs`](../crates/tm-daemon/src/store.rs)):

```text
runs/<id>/events.jsonl    the run; replaying it rebuilds phase and page states
runs/<id>/changes.jsonl   what was committed, and by which model
runs/<id>/ledger.jsonl    what every agent call cost
runs/<id>/inflight.json   commands started but not finished
runs/<id>/state.json      per-run and per-unit resume checkpoint
runs/<id>/merged/<page>   a page merged but not yet recorded in the event log
```

Replay rebuilds the phase, but `Run::step` only returns commands for the event just applied, so a command in flight at a crash is not recovered by replay alone. [`crates/tm-daemon/src/resume.rs`](../crates/tm-daemon/src/resume.rs) keeps the `inflight.json` commands that the rebuilt state still needs, then adds commands implied by the phase: pages still `Building` are spawned again, a flagged page's objection is read back from the log, and a review with no inflight file is recomputed from the plan.

## Isolation model

- [`crates/tm-harness/src/sandbox.rs`](../crates/tm-harness/src/sandbox.rs) builds bubblewrap arguments and Seatbelt profiles. The filesystem is read-only; `/tmp` and the home directory are replaced by scratch mounts; only the worktree and the harness's own state directories are writable. Toolchains under the home directory are mounted read-only.
- A worker's shell commands are children of the sandboxed process, so they get the same mounts.
- ACP harnesses use bubblewrap when it is usable, else Seatbelt. Claude Code is wrapped only when bubblewrap is usable ([`crates/tm-harness/src/claude.rs`](../crates/tm-harness/src/claude.rs)). Codex is started with its own `--sandbox`.
- In Code Mode, ACP workers get a read-only worktree mount so native writes fail and are turned into a refusal that points back to `run_code` ([`crates/tm-harness/src/acp.rs`](../crates/tm-harness/src/acp.rs)).
- A harness that is not confined gets no shell; the run log reports it once.

## Ownership and merges

- Each plan unit declares an `owned_glob`. Plan checks reject overlapping owned globs and a unit that owns the whole repository ([`crates/tm-daemon/src/gates.rs`](../crates/tm-daemon/src/gates.rs)).
- At unit merge ([`crates/tm-daemon/src/engine.rs`](../crates/tm-daemon/src/engine.rs)), changed files outside the owned glob are dropped and logged as `stray_files_ignored`, unless they are locked contracts or denied by policy, which fail the unit. Symlinks are refused. A file changed by two parallel workers is not merged.
- Note: [GUIDE.md](GUIDE.md#the-brakes) says a write outside the page's glob fails the attempt. The current merge code drops non-sensitive stray files instead.
- [`crates/tm-daemon/src/merge_queue.rs`](../crates/tm-daemon/src/merge_queue.rs) serializes merges of concurrent runs per project. If the base branch moved since the run started, the run branch is merged into a temporary detached worktree and checked there; on failure the base is left untouched.

## Approvals and network boundaries

- Draft sending compares the caller's `reviewed_payload` with the stored draft under the lock that claims the draft, and refuses with `Review the current draft before sending.` if they differ ([`crates/tm-daemon/src/bot_cards.rs`](../crates/tm-daemon/src/bot_cards.rs)).
- Daemon fetches are HTTPS-only and pass an SSRF check that resolves the host and refuses private or local addresses ([`crates/tm-daemon/src/web_access.rs`](../crates/tm-daemon/src/web_access.rs)). Daemon-side egress is checked against project host rules and logged to `.taskmaster/egress.jsonl` ([`crates/tm-daemon/src/egress.rs`](../crates/tm-daemon/src/egress.rs)).
- `--offline` or `TASKMASTER_OFFLINE=1` disables web search, fetch and advisory lookups.
- The server binds loopback by default. `--lan` exposes it to the local network, where a pairing code or link is the access control.

## Code graph

[`crates/tm-flow`](../crates/tm-flow) builds a deterministic graph with one JSON shard per source file under `.flow/` and a derived SQLite index. Search combines BM25, subtoken splitting, hashed character trigrams and graph centrality; `impact` computes reverse blast radius and `taint` traces static source-to-sink paths. `tm-flow bench` runs its built-in retrieval comparison. See [`crates/tm-flow/README.md`](../crates/tm-flow/README.md).

## Benchmarks

Recorded results and their caveats are in [BENCHMARKS.md](BENCHMARKS.md) and [bench/README.md](../bench/README.md). The tinydb, calcx and TB-15 prompts, graders and raw metrics are not committed, so those tables cannot be reproduced from this repository alone.

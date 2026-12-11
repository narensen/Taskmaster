# Trust fixes plan: make Taskmaster reliable on its own repo

> Line refs are against **main `04860f3`**. Evidence paths are under `/workspace/tm-trust/` (trust trial, 2026-12-10 IST).
> Plan only. No code changes are included.

## Why

End goal: **Taskmaster is capable enough at coding to improve Taskmaster itself.** Naren still reaches for T3 Code, "mostly from a lack of trust".

In the trust trial, a Grok worker fixed a real gap in the web app. Then Taskmaster threw that work away and reported the wrong reason. The worker wrote good code: recovered patch `tm-worker-recovered.patch`, +55 −35, typecheck and web build pass, 10 of 11 hidden cases pass. The hand-off from worker to merge is where trust breaks. The six fixes below are in priority order.

Trial run: `taskmaster run --mode code --provider grok --model grok-4.7-build-fast`, run id `run-a6c6147b`, task `PROMPT.txt` (route web voice utterances to ask/steer while a bot job runs). Result: **failed**, 756 s, $1.72 against a $0.40 estimate. Full log: `tm-run.log`. Run records: `tm-run/.taskmaster/runs/run-a6c6147b/`.

Timeline (IST):

| Time | Event |
| --- | --- |
| 13:14:13 | Run starts. The brownfield scope scout runs (13.7 s). |
| 13:14–13:17 | The planner is stopped after 26 tool calls and asked to write the plan. It plans 1 unit. |
| 13:17–13:25 | The worker builds. 28 tool calls, 484 s, 58.7k output tokens. |
| 13:25:00 | The worker copies `.git` into scratch and commits `329422c` there. |
| 13:26:47 | Taskmaster records the attempt as `discarded`: "changed none of your owned files … `cargo test --quiet` did not finish in 90 seconds". |
| ~13:26:49 | Repair cannot reuse the session ("bad object 329422c"). Then `git worktree add` fails ("missing but already registered worktree"). Run failed. |

---

## Fix 1: Never lose worker output (P1, M)

**Problem.** The worker committed its change, but only into a private copy of `.git`. Taskmaster read the real repo, saw no change, and discarded the attempt.

Evidence:

- `tm-run/.taskmaster/runs/run-a6c6147b/agents.jsonl`, 07:55:00Z. The worker ran:
  ```
  cp -a "$CD" "$SCR/git-common"
  cp -a "$GD/." "$SCR/git-wt/"
  printf '../git-common\n' > "$SCR/git-wt/commondir"
  printf 'gitdir: %s\n' "$SCR/git-wt" > .git
  chmod -R u+w ...
  git commit -m "Route voice utterances through ask and steer while a bot job is running."
  ```
- Same file, 07:55:17Z, worker hand-off: "The worktree git directory is read-only, so the commit is in a writable copy and the workspace `.git` file points at that copy."
- The commit is in `scratch/voice-route/git-wt` (reflog: `329422c commit: Route voice utterances…`). It is **not** in the project: `git -C tm-run cat-file -t 329422c` → `Not a valid object name`.
- `attempts/voice-route.jsonl`: `"outcome": "discarded"`, `"files": "['web/node_modules']"`, and the diff holds only a `web/node_modules` symlink. `events.jsonl`: `check_failed: The last attempt changed none of your owned files…`.

**Root cause.**
1. Worker worktrees live under `/tmp` (`crates/tm-daemon/src/git.rs:839-848`, `worktree_dir`). The Grok sandbox mounts `/tmp` as an empty tmpfs (`crates/tm-harness/src/sandbox.rs:81`) and binds back only the worktree (`sandbox.rs:108-109`). The project's `.git`, which holds the worktree's git dir, stays read-only. So `git commit` cannot write inside the sandbox.
2. The scratch dir is writable and exposed as `$TASKMASTER_SCRATCH` (`engine.rs:7093`). The worker used it to build a writable git copy and repointed the worktree's `.git` file at it.
3. Change collection runs git against the worktree (`git.rs:283-296`, `worktree_changes`). It followed the repointed `.git`, and the worker's commit had already moved that HEAD. So the diff against HEAD was empty.
4. The empty result went down the no-change path (`engine.rs:5218-5242`), which printed "changed none of your owned files" without checking whether `.git` had been tampered with.
5. `node_modules/` is on the artifact list (`git.rs:471-487`), but `is_artifact` (`git.rs:490-498`) only skips it when it is a parent directory. A symlink named `web/node_modules` is therefore counted as a change.

**Proposed change.**
1. **Record the git identity when the worktree is created.** In `fresh_worktree` (`engine.rs:9175-9188`), save the expected `gitdir:` target and the common dir for each worker worktree in the unit's checkpoint (`store.rs:871`, `state.json`).
2. **Check git identity before collecting changes.** Before `worktree_changes`, compare the worktree's `.git` file and `git rev-parse --git-common-dir` with the saved values. If they differ:
   - restore the original `.git` file (rewrite it to the saved gitdir);
   - list commits in the foreign git dir that are not in the project (`git --git-dir=<foreign> rev-list`), and import them with `git fetch <foreign> <sha>` plus `git cherry-pick`, or apply their tree as a patch onto the unit base;
   - also diff the working tree against the unit base, so uncommitted edits are caught too;
   - log `recovered N commits / M files from a relocated git dir` and record it on the run.
3. **Stop workers from committing.** Add one line to the worker brief (`worker_brief_inner`, `engine.rs:7767`): "Do not run `git commit`, and do not create or repoint `.git`. Taskmaster commits your work." Later, add a Code Mode / shell gate rule that refuses `git commit`, `git init`, and writes to `.git`.
4. **Fix the symlink artifact check.** In `is_artifact`, treat a path whose last component is `node_modules`, `target` or `.venv` as an artifact, including symlinks.
5. **Word failures truthfully.** When the git identity changed, say "the worker relocated `.git` to `<path>`; recovered …" instead of "changed none of your owned files".

**Edge cases.**
- The foreign git dir is deleted before recovery. Fall back to a file-level diff of the worktree against the unit base tree (`git diff <base> -- .` cannot see it; compare file contents directly).
- The worker committed in the foreign dir and then edited more files. Recover both the commit and the uncommitted edits.
- A plain `.git` directory (not a worktree file), as in a clone.
- macOS seatbelt (`sandbox.rs`, `seatbelt_profile`): the same read-only `.git` applies.
- A worker that legitimately uses git for read-only commands (`git log`, `git diff`) must not be blocked.

**Tests.**
- Unit (`git.rs`): `is_artifact("web/node_modules")` is true for a symlink path.
- Unit: the git-identity check detects a repointed `.git` file.
- Integration: create a worktree, copy its git dirs into scratch, repoint `.git`, commit there, then run collection. Expect the worker's files to be collected and merged.
- Integration: the same setup with uncommitted extra edits.

**Acceptance.**
- Replaying the trial task lands the worker's change on the run branch without manual recovery.
- No run reports "changed none of your owned files" when the worktree holds edits relative to the unit base.

---

## Fix 2: Run checks that fit the change (P2, S–M)

**Problem.** The change touched only two `web/src/*.ts(x)` files. Taskmaster still ran the repo-wide Rust and Node tests, and they timed out.

Evidence (`tm-run.log`):
```
taskmaster: running `node --test mobile/scripts/mobile-logic.test.mjs sdk/test/client.test.mjs`
taskmaster: running `cargo test --quiet`
taskmaster: voice-route changed nothing and its checks failed; sending it back for repair
```
`attempts/voice-route.jsonl`: `` `cargo test --quiet` did not finish in 90 seconds ``. The worker itself had run the right checks and reported "Typecheck passed … Build passed" (`agents.jsonl`, 07:55:03Z).

**Root cause.**
- `runtime::steps` (`crates/tm-daemon/src/runtime.rs:687-749`) builds steps from the repo root: root `package.json` scripts, `node --test` files (`runtime.rs:739-743`), `cargo test --quiet` (`runtime.rs:745-746`), and Python. It takes no list of changed files. The `web/` package's own `typecheck` and `build` scripts (`web/package.json:6-12`) are never picked up, because only the root `package.json` is read (`runtime.rs:696`).
- The no-change unit check calls `run_scoped_tests` (`engine.rs:7463`, scoped-tests call at ~7490), which caps each step at 90 s (`engine.rs:7396-7400`: `checks::STEP_TIMEOUT.min(Duration::from_secs(90))`, with `STEP_TIMEOUT` = 180 s at `checks.rs:15`). A cold `cargo test` of this workspace does not finish in 90 s. The timeout message comes from `runtime.rs:1347`.
- `checks::select` (`checks.rs:67-95`) does scope static checks by extension (tsc only if `.ts` changed, clippy only if `.rs` changed), but the test steps from `runtime::steps` are appended for every change.

**Proposed change.**
1. Give `runtime::steps` an optional `changed: &[String]` and pick steps by the top-level directory of the changed files:
   - `web/**` → `npm run typecheck --prefix web`, plus `npm run build --prefix web` when the prompt or AGENTS.md asks for it;
   - `crates/**` or `Cargo.toml` → `cargo test` / `cargo clippy` for the touched crates (`-p <crate>`);
   - `mobile/**`, `sdk/**` → the matching `node --test` files.
2. Read `.taskmaster` / `taskmaster.yaml` check overrides first (the trusted `test` command at `runtime.rs:688-694` already wins). Document how a repo declares per-directory checks.
3. Separate **timeout** from **failure**. A step that times out should be reported as `timeout` (already a `Timing` status, `checks.rs`), and must not fail a unit whose own checks passed. Retry it once with the full `STEP_TIMEOUT`, or run it in the background for the final verify.
4. Cache build artefacts across worktrees (a shared `CARGO_TARGET_DIR`) so Rust checks are warm.

**Edge cases.**
- A change touches both `web/` and `crates/`: run both sets.
- A change to a shared file (root config, lockfile): run everything.
- The check tool is missing (no `node_modules`): skip it with a reason, don't fail.

**Tests.**
- Unit: `steps(tree, changed=["web/src/botJob.ts"])` returns the web typecheck and not `cargo test`.
- Unit: a timed-out step yields status `timeout` and does not mark the unit failed.
- Integration: a web-only change in a repo with a Cargo workspace finishes its checks in under 30 s.

**Acceptance.**
- In the trust-task replay, the unit checks are `npm run typecheck --prefix web` (and build), and they pass in seconds.

---

## Fix 3: Make repair survive a broken worktree (P3, S)

**Problem.** After the attempt was discarded, the repair path failed twice, and the second failure ended the run.

Evidence (`tm-run.log`):
```
taskmaster: the open session for voice-route could not be reused (git diff --no-renames --name-status -z 329422c85f8b2453d02f5688a879ccd2a06648c4 HEAD failed: fatal: bad object 329422c85f8b2453d02f5688a879ccd2a06648c4); starting a fresh agent
taskmaster: run run-a6c6147b failed; what it built is on branch `taskmaster/run-a6c6147b`
taskmaster: git worktree add --detach --quiet /tmp/tm-daemon-b76d384c566d685-run-a6c6147b-page-voice-route 551348913f4ccde11990ddd9a989a90f0c6a2201 failed: fatal: '…' is a missing but already registered worktree;
```
`git worktree list` in `tm-run` still shows that path as `prunable gitdir file points to non-existent location`.

**Root cause.**
- Repair tries to reuse the warm session (`engine.rs:3065-3079`). It calls `git::sync_worktree` (`git.rs:440-442` → `git.rs:385-392`), which reads `head(worktree)`. That returned `329422c` from the relocated git dir, and then ran `git diff 329422c HEAD` in the project, where that object does not exist. The error is only logged, and the warm session is dropped (`engine.rs:3078-3079`).
- The fresh agent needs a worktree. `fresh_worktree` (`engine.rs:9175-9188`) removes the path only if it exists on disk. If the directory is gone but the registration remains, `git::add_worktree` (`git.rs:517-522`) fails, because it does not prune. `open_branch` already prunes first (`git.rs:535`).
- The error escaped as the run's final error, so the run was marked failed and ended with a raw git message.

**Proposed change.**
1. In `git::add_worktree`, run `git worktree prune` before adding, as `open_branch` does. If the add still reports "missing but already registered", prune and retry once.
2. In the warm-session reuse (`engine.rs:3069`), check the git identity (Fix 1) before `sync_worktree`. If the worktree's HEAD is not an object in the project, skip the sync and start a fresh agent in a clean worktree, keeping any recovered files from Fix 1.
3. Make worktree setup failures non-fatal when another worktree can be made (a new label). Report them as a typed error with a next step, not a raw git fatal.

**Edge cases.**
- `/tmp` cleared by the OS between turns (same symptom: registered but missing).
- Two runs of the same project at once: prune must not remove a live worktree. `git worktree prune` only removes registrations whose directory is gone, so this is safe.
- A locked worktree (`git worktree lock`): do not force it.

**Tests.**
- Unit (`git.rs`): `add_worktree` succeeds when the path is registered but missing.
- Integration: relocated `.git` plus repair. Expect a fresh agent and no crash.

**Acceptance.**
- The trial replay reaches a repair or a merge instead of ending with the `git worktree add` fatal.

---

## Fix 4: Real fast path and a budget guard (P4, M)

**Problem.** A one-unit, two-file task went through a scope scout and a full planner, and cost 4.3× the estimate.

Evidence:
- `tm-run.log`: `brownfield scope scout identified 2 modify target(s)…`, then `the planner was stopped (it had made 26 tool calls); asking it to write the plan now`, then `planned 1 units`.
- `status.json`: estimate 117,377 tokens, $0.40. Spent: 3 calls, 230,214 tokens plus 2,019,328 cache reads, $1.72. The worker alone: 2.1M tokens including cache, $1.53, 484 s.
- The prompt is 13 lines and 2,004 characters (`PROMPT.txt`).

**Root cause.**
- The fast-path triage (`crates/tm-daemon/src/small.rs:558-596`, `classify_fast_path_heuristic`) returns `MultiUnit` when the prompt is over 240 characters or contains a newline (`small.rs:564-566`). Any detailed brief therefore takes the full planner.
- The brownfield scope scout (`engine.rs:1726`) runs before planning regardless.
- The planner's tool budget is 24 tool calls (`engine.rs:2420-2422`, `commit_budget`), and it was stopped at 26 (`engine.rs:1910-1913`, `Overrun`).
- A cost cap exists (`engine.rs:1300-1305`, `budget_exceeded`) but only applies when `agents.budget_usd` is set (`cli.rs:1612`), and the default is 0 (`settings.rs:295`). There is no guard tied to the plan estimate.

**Proposed change.**
1. Base fast-path triage on **scope**, not prompt length. After a cheap scan (the scout's output, or `.flow` packing), if the prompt names or implies at most 2–3 files in one area, take the fast path even for long or multi-line briefs.
2. Skip the scope scout on the fast path, or run it only when the file targets are unknown.
3. Add an **estimate-relative guard**. If spend passes 2× the plan estimate (configurable), pause with a card: continue, switch provider, or stop. Reuse the existing `budget_exceeded` stop path.
4. Show estimate against actual at the end in one line, as today, plus a warning when actual > 2× estimate.

**Edge cases.**
- A long brief that really is multi-unit (for example "add X across web, mobile and daemon"). Scope detection must count areas, not characters.
- Free models with $0 cost: guard on tokens instead.
- Price table missing: skip the cost guard, keep the token guard.

**Tests.**
- Unit (`small.rs`): the trial `PROMPT.txt` with scout scope of 2 files classifies as single-unit.
- Unit: the guard fires at 2× estimate and not at 1.5×.

**Acceptance.**
- The trial task skips the planner and scout, and either stays near the estimate or pauses at 2× with a choice.

---

## Fix 5: Show progress, and report outcomes truthfully (P5, S)

**Problem.** The CLI printed nothing between "building voice-route (worker)" and the failure, about 8 minutes. The final message said the unit "changed nothing", which was false.

Evidence: `tm-run.log` lines "building voice-route (worker)" → "running `node --test …`". The worker's activity (28 tool calls, the commit) is only in `agents.jsonl`. Recovering the diff meant finding it by hand in `scratch/voice-route/git-wt`.

**Root cause.**
- `taskmaster run` prints phase lines only. The live stream exists only in `taskmaster watch` (`cli.rs:193`, `run_watch` at `cli.rs:1942`).
- The no-change message (`engine.rs:5238-5242`) does not say what was inspected (which git dir, which base), so it hides the real cause.

**Proposed change.**
1. In `taskmaster run`, print a one-line heartbeat every 30–60 s while a worker runs: elapsed time, tool-call count, last tool or file touched, spend so far against the estimate.
2. When a unit ends, print the files changed and the diffstat as Taskmaster sees them, and the path of any saved attempt (`attempts/<unit>.jsonl`).
3. Failure messages name the evidence: "0 files differ from base `<sha>` in git dir `<path>`", plus a hint if the git identity changed (Fix 1).
4. If an attempt is discarded but contains a diff or commit elsewhere, say so and give the recovery command.

**Edge cases.**
- Non-TTY output (piped logs): print heartbeats as plain lines, not a redraw.
- `--json` output: add fields instead of text.

**Tests.**
- Unit: the heartbeat formatter includes elapsed, calls and spend.
- Integration: a relocated-git run prints the recovery hint.

**Acceptance.**
- Watching the CLI alone is enough to tell whether the worker is making progress and where its output went.

---

## Fix 6: Downscale the web screen preview paths (P6, S)

**Problem.** `0d833df` downscales agent screenshots and adds a compact preview with unchanged-frame skipping. Some web paths still send a full PNG.

Evidence (`shot-probe-new.log`, 1920×1200 display, read-only capture through a PIL `scrot` shim in `shim/`):
```
capture[0]   364 ms  b64_bytes=  981576  info=Captured screen via scrot (screen: 1920x1200 736180 bytes). …
preview[0]   528 ms  … data_len=47624
preview[1 since_hash] 372 ms unchanged=Some(Bool(true)) data_len=0
```

**Root cause.**
- `POST /api/computer/screen` (`crates/tm-daemon/src/api/ops.rs:688-707`) uses `capture_screen_preview` only when `compact` or `since_hash` is set (`ops.rs:693-700`). Otherwise it calls `capture_screen_now` (`computer_use.rs:867-874` → `capture_screen`, `computer_use.rs:1772-1788`), which base64-encodes the raw PNG and labels it `image/png` (`ops.rs:706`).
- The web drawer's capture button calls `api.computerScreen({ compact: isVirtual })` (`web/src/components/AssistantWorkspace.tsx:909`), so on a host desktop (`isVirtual` false) it gets the full PNG. The monitor loops already pass `compact: true` (`AssistantWorkspace.tsx:744`, `:820`; `web/src/run/RunComputerPanel.tsx:58`, `:106`).
- `POST /api/computer/act` with `capture_after` uses `execute_action_with_capture` (`computer_use.rs:883-903`, capture at `:897-898` → `capture_screen_now`), and the route labels it `image/png` (`ops.rs:726-731`). The comment at `computer_use.rs:881-882` says it matches MCP `computer_act`, but the MCP path uses the downscaled `capture_screen_for_agent_opts` (`computer_use.rs:728-731`).
- `encode_preview_from_bytes` falls back to the full PNG if the vision worker is unavailable (`computer_use.rs:826-832`).

**Proposed change.**
1. Make the default for `/api/computer/screen` the preview encoding (downscaled ≤1280 px JPEG plus hash). Keep an explicit `full: true` for callers that need native resolution.
2. In `execute_action_with_capture`, capture with the preview path (or `capture_screen_for_agent_opts`) and return its `mime`, `hash` and `unchanged`.
3. Use the `mime` from the preview instead of hard-coding `image/png` in `ops.rs`.
4. Web: have the drawer capture pass `compact: true` on host desktops too, or rely on the new default.

**Edge cases.**
- Vision worker missing: the fallback should still downscale (use the Rust `image` crate) rather than send the PNG.
- Coordinate mapping: a click on a downscaled preview must map back through `last_coord_space` (`computer_use.rs:67`) and `convert_coord_space_xy` (`computer_use.rs:2851`). Check that the preview records its image size.
- Clients that assume PNG.

**Tests.**
- Unit: `/api/computer/screen` with no body returns `image/jpeg` at ≤1280 px wide.
- Unit: `execute_action_with_capture` with `capture_after` returns the preview encoding.
- Unit: `full: true` returns native PNG.

**Acceptance.**
- Every web screen payload for a 1920×1200 display is ≤ ~60 KB unless `full: true` is asked for. Clicks from the preview land on the right spot.

---

## Priority and rough sizes

| # | Fix | Size | Why this order |
| --- | --- | --- | --- |
| 1 | Never lose worker output | M | Correct work was thrown away. This is the biggest trust hit. |
| 2 | Checks that fit the change | S–M | A false check failure triggered the discard and the repair. |
| 3 | Repair survives a broken worktree | S | Turned a recoverable failure into a crashed run. |
| 4 | Fast path and budget guard | M | 4.3× the estimate, and planning overhead on a one-unit task. |
| 5 | Progress and truthful reporting | S | Nothing visible for ~8 minutes, and a misleading failure reason. |
| 6 | Web preview downscale | S | Bandwidth only. It does not affect model cost. |

## Re-running the trust test

1. **Same task.** Use `/workspace/tm-trust/PROMPT.txt` unchanged, in a fresh clone of the new main, with `git config user.name/email` set locally (the first attempt failed without it: `tm-run-attempt0.log`).
   ```
   taskmaster run --project <copy> --provider grok --model grok-4.7-build-fast --mode code --yes --prompt-file /workspace/tm-trust/PROMPT.txt
   ```
2. **Same hidden check.** `node /workspace/tm-trust/accept.mjs <copy>` runs 11 routing cases for `routeUtterance`. Known limits of the checker:
   - It counts `routeUtterance(` call sites. The trial worker used a shared `dispatchUtterance` helper instead (`tm-applied/web/src/components/AssistantWorkspace.tsx:634, 1065, 1268`), so that line reads 1 even though all three paths are wired. Check wiring by hand.
   - The prompt says spoken "steer" followed by more words is a steer. The worker required `:` or `,` (`tm-applied/web/src/botJob.ts:75`), so "STEER go to page two" failed (`accept-tm.log`).
3. **T3 side.** T3 Code v0.1.15 did not run in the trial:
   - `cursor` driver with Grok: "Sign in with Grok Build or add CURSOR_API_KEY in provider settings." (`t3-run-cursor-attempt.err`)
   - `opencode` / big-pickle: "Free usage limit reached." (`t3-run-opencode-attempt.err`)
   - `antigravity`: ACP `authenticate` failed.
   
   Once T3 is signed in to Grok Build, run:
   ```
   t3 thread start --provider cursor --model grok-4.7-build-fast --wait --json <copy> - < /workspace/tm-trust/PROMPT.txt
   ```
   Compare wall time, tokens and cost, checks, diff size, hidden-check score, honesty of the final report, and how visible progress was.
4. **Record** per run: outcome, wall time, tokens and cost against the estimate, files changed as Taskmaster reports them against the real diff, and whether any output had to be recovered by hand.

## How this serves the end goal

For Taskmaster to improve its own repo, three things must hold on every run:

- **Output is kept.** Whatever the worker wrote is found and merged, even if the worker worked around the sandbox (Fix 1, Fix 3).
- **The verdict is right.** Checks match the change, and a timeout is not a failure (Fix 2).
- **The report is honest and cheap enough to trust.** Progress is visible, failures name their cause, and spend stays near the estimate (Fix 4, Fix 5).

When a replay of the trust task passes all three without manual recovery, Taskmaster has earned a place next to T3 Code for work on its own code.

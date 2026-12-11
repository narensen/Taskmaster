# Taskmaster fix plan (against origin/main f30121d)

Written Dec 11 2026 against origin/main f30121d. This is a plan: it describes fixes, it does not apply them. Evidence came from read-only `git`, `gh run view/list`, benchmark run logs, and by-hand builds/tests in throwaway copies.

## 0. Summary

Six independent fixes, each its own commit with its own tests. Order and push steps are in section 6.

| ID | Fix | Why | Section |
|---|---|---|---|
| C1 | Sandbox: mount a symlinked venv at its real path, allow-list venv paths | Grok workers in Python projects die at startup | 2 |
| C2 | Import gate: stop flagging `from pkg import submodule`; give an actionable message; fix the planner rule wording | False or mis-explained "contract failure" in 3 of the 4 flagged full runs of the ablation benchmark (all three involve the package `__init__.py`), wasted repair call each time | 3 |
| C3 | Contract mutation gate: reason + no caching of Inconclusive + log every non-Caught outcome | Latent: a contract test that could not run is invisible and sticky | 4 |
| C4 | Verify report: say why a check failed (`setup ... failed` has no reason) | "verify: setup 0.3s failed" in 7 benchmark runs, nothing says why | 5 |
| C5 | CI repair: `ci-fix` merge, e2e text, `default-run`, Python tests skip locally | Main CI red since Nov 20, nightly eval gate red since Nov 27 | 1 |
| C6 | `fixes.spec.ts` text (small, part of C5 branch) | e2e regression from 1441e34 | 1.3 |

## 1. CI (C5, C6)

### 1.1 Current state (run 48825204251 on f30121d; nothing in the 12 new commits touches CI files)
- web: `scripts/check-case.sh` exit 127, because the job's `defaults.run.working-directory: web` makes the step run in `web/` (ci.yml:47). Since Nov 19 (fe1597f). The rest of the web job never runs on main; I ran it by hand on f30121d and it passes (`npm ci`, `tsc -b`, `vite build`, site tests 8/8, `node build.mjs --offline`), as do the mobile logic tests (9/9) and the sdk test.
- test: 3 failures, all environment (no pytest/openpyxl/python-pptx on the runner): `doc_tools::tests::create_xlsx_and_tm_theme_module_work_end_to_end` (doc_tools.rs:1403), `doc_tools::tests::custom_doc_script_builds_pptx_into_output_path` (doc_tools.rs:1343), `gates::tests::mutation_gate_runs_in_isolated_temp_copy_with_project_test_command` (gates.rs:2448, verdict `Inconclusive` because pytest is missing). 669 others pass; clippy passes.
- e2e (3 failed, 100 passed): `race.spec.ts:5` (fixture has no second provider), `runview.spec.ts:127` (Ctrl+K pressed before the app mounted; slower boot after the bots/voice commits), `fixes.spec.ts:356` (new, 1441e34).
- desktop: green (main already has the fix). Drop PR #19's desktop `main.rs` hunks.
- Nightly Eval Regression Gate: red since Nov 27. Since Nov 29: `cargo run -p tm-daemon -- eval ...` fails with "could not determine which binary to run" because commit cf6a3d6 (Nov 28) added `[[bin]] taskmaster` to `crates/tm-daemon/Cargo.toml` with no `default-run`. PR #19 does not fix it.
- PR #19 (`ci-fix`, 1229667): open, conflicts with main in `desktop/src-tauri/src/main.rs`, `site/src/site.css`, `web/e2e/menus.spec.ts`, `web/e2e/site.spec.ts`; `web/e2e/runview.spec.ts` and `web/src/styles.css` auto-merge.

### 1.2 Steps (branch `ci-fix`)
1. `git merge origin/main` (normal merge commit, never rebase). Resolve the 4 conflicts to **main's side** (`git checkout --theirs <file>` for each, then `git add`): main already has equivalent or better fixes for each (verified: main's e2e and desktop jobs pass with them). Check `web/e2e/runview.spec.ts` still contains PR #19's `await expect(page.getByRole("button", { name: /^Search/ })).toBeVisible();` before `Control+k` (d092c69).
2. Commit "e2e: MCP row text after the no-pill change" (C6): `web/e2e/fixes.spec.ts:421` `toContainText("Schema changed!")` -> `toContainText("Schema changed")`; `:423` `toContainText("Schema pinned")` -> `toContainText(/schema pinned/i)`. Cause: 1441e34 turned the badges in `web/src/settings/OpsPanels.tsx:526-528` into plain text ("schema pinned", "Schema changed — review tools"). The UI stays as is (it follows the no-pills rule). Run the whole spec locally once: only line 421 was reached in CI, lines 422-470 (Launch UI, registry search, Rules & Pack tab) are unproven.
3. Commit "eval gate: default-run" : in `crates/tm-daemon/Cargo.toml` `[package]` add `default-run = "tm-daemon"`. Run `cargo run -p tm-daemon -- eval --suite bench/suite --check-only` and `cargo clippy -p tm-core -p tm-daemon --all-targets -- -D warnings` locally first (the clippy step after it has not run since Nov 29).
4. Commit "tests: skip Python-dependent tests when the tooling is missing" (decision D6): add a helper in `crates/tm-daemon/src/tests.rs` (or a small `test_support` fn used by both modules): `fn py_ready(module: &str) -> Result<(), String>` that runs `python3 -c "import <module>"` (or checks the doc-venv for doc_tools). At the top of the 3 tests (doc_tools.rs:~1343 and ~1403, gates.rs:~2397) `if let Err(why) = py_ready(..) { if std::env::var_os("TM_REQUIRE_PY_TESTS").is_some() { panic!("{why}") } eprintln!("skipping: {why}"); return; }`. In `.github/workflows/ci.yml` set `TM_REQUIRE_PY_TESTS: "1"` on the test job so CI can never silently skip. (ci.yml edit is a normal repo change on this branch, not a workflow trick around billing.)
5. Push `ci-fix`, wait for 4/4 green on the PR run, then merge PR #19 normally (merge commit).

### 1.3 Done criteria
PR run: test, web, e2e, desktop all SUCCESS; main's next push run green; one manual dispatch of "Eval Regression Gate" green (needs approval, see section 7).

## 2. C1: sandbox venv symlink

### 2.1 Root cause (reproduced with bwrap 0.12.0)
- `crates/tm-daemon/src/runtime.rs:1162 link_cached_venv` makes `<project>/.taskmaster/runs/<id>/venv` a symlink to `~/.cache/taskmaster/venvs/py-<stamp>` (cache root: `default_venv_cache_root`, runtime.rs:1144). Introduced by e0f333a (Dec 10).
- `crates/tm-daemon/src/engine.rs:7382 shell_for` pushes both the link and its canonical target into `ShellScope.readable` (push_venv closure 7425-7433, `readable.extend(candidate_venvs)` 7451) and sets `TASKMASTER_SHARED_VENV` to the first candidate = the link (7447-7449).
- `crates/tm-harness/src/sandbox.rs:93-95` (`bwrap_args_with`) and `:143-145` (`bwrap_ro_probe_args`) do `--ro-bind dir dir` for each readable dir. bwrap refuses a symlink destination ("Can't mount on symlink destination") whenever the link sits in a visible tree (project outside `$HOME` and `/tmp`); the bind works only when the link's parent is under a path hidden by `--tmpfs`. bwrap exits at once, the grok worker's stdout closes: "agent closed its output during initialize".
- The tm-ablation workaround (`&& !dir.is_symlink()` at both sites) fixes the crash when the project is outside `$HOME`/`/tmp`, but when the project is under the hidden `$HOME` the link disappears while `TASKMASTER_SHARED_VENV` still names it, and a symlink-only entry mounts nothing silently.

### 2.2 Steps
1. `sandbox.rs`: add `fn mount_target(dir: &Path) -> Option<PathBuf>` = `std::fs::canonicalize(dir).ok().filter(|p| p.is_dir())`. In both loops: compute `mount_target`, dedupe with a local `BTreeSet<PathBuf>`, emit `--ro-bind real real`. Leave `TOOL_DIRS` loops as they are. Seatbelt needs nothing.
2. `engine.rs shell_for` (7424-7451): (a) validate each candidate before `push_venv`: canonical path must contain `pyvenv.cfg` and `bin/python` (or `Scripts/python.exe`), and lie under one of: the run directory, `self.project`, `self.tree`, `runtime::default_venv_cache_root()`. Else drop it and `eprintln!("taskmaster: ignoring venv {p}: outside the project and the venv cache")`. (b) set `TASKMASTER_SHARED_VENV` to the canonical path (the last pushed candidate for that venv), not the link.
3. `resolve_env_path` (engine.rs:12121-12134) is left alone (its callers validate).
4. Do not copy the rest of the tm-ablation diff (engine.rs/small.rs research toggles).

### 2.3 Security
- `--ro-bind` only: no write access to the shared cache from a worker (verified: `touch` inside fails).
- Real hazard: `.flow/env.json` is committed in the repo and its `venv` field takes any absolute path; with canonicalize an untrusted repo could get a directory like `~/.ssh` mounted read-only into the worker (exists since cc12a1d; the allow-list in step 2a closes it). A worker cannot repoint the run-dir link after launch: args are computed before the sandbox starts and the run dir is outside the worktree bind (check that in the test below).

### 2.4 Tests
- sandbox.rs unit (tests module at line 322; existing venv tests at 429 and 459 use real dirs only): symlink in `readable` => exactly one `--ro-bind <real> <real>` and none for the link; link + real both given => one mount; dangling symlink => nothing, no panic; same for `bwrap_ro_probe_args`.
- sandbox.rs real-bwrap (skip if `!bwrap_usable()`, pattern of line 379): project dir under `std::env::current_dir()` (not `/tmp`, which hides the bug) with `venv -> real`; inside the sandbox `cat <link>/pyvenv.cfg` works, `<link>/bin/python -c pass` runs, `touch <real>/x` fails. Second variant: `home` = a tempdir containing the project (hidden-home case), asserting `TASKMASTER_SHARED_VENV` exists inside.
- engine.rs: `shell_for` returns the canonical path in `TASKMASTER_SHARED_VENV` for a linked venv; a `.flow/env.json` venv of `/etc` (or any dir without pyvenv.cfg, or outside the allow-list) is rejected and logged.
- Done: all new tests green, existing sandbox tests green, clippy clean, and a Grok worker in a Python project with a cached-venv link starts and runs `pytest` (manual check on the box with the benchmark project; do not touch tm-ablation).

## 3. C2: import gate false positives ("contract failures" in the ablation benchmark runs)

### 3.1 What the benchmark runs showed
The contracts-vs-no-contracts ablation benchmark (a build of c11d1b1 plus a local sandbox patch; condition "full" = contracts and gates). The "contract failures" are these `verify` failures in the run logs, one per run, each costing a repair (an extra agent call); this is the "repairs 1.0 ± 0.0" column in the calcx results table and part of the contracts condition's extra uncached tokens:
```
calcx-full-r1     - cli: calcx/cli.py imports calcx/__init__.py, which belongs to page `engine`. ...
calcx-full-r2     - cli: calcx/cli.py imports calcx/__init__.py, which belongs to page `evaluator`. ...
calcx-full-r3     - eval: calcx/evaluate.py imports calcx/parse.py, which belongs to page `parse`. ...
mdtodo-full-r2    - storage: tests/test_storage.py imports mdtodo/__init__.py, which belongs to page `app`. ...
```
(each followed by: "Sibling pages in the same phase may share code only through contracts or a declared `depends_on`."). Logs: the benchmark's per-run `log` files and each run's `changes.jsonl` (`verify_failed`). Flagged in 4 of the 4 finished full runs that reached verify (calcx r1-r3, mdtodo r2); mdtodo-full-r1 timed out before verify and mdtodo-full-r3 was still running.

### 3.2 Root causes (origin/main f30121d)
- Message source: `crates/tm-verify/src/graph.rs:121-125` in `ImportGraph::cross_page_imports` (starts line 76). The edge comes from `crates/tm-verify/src/languages.rs:301-331 python_connections`: for `from pkg import name` it adds an edge to `pkg` (line 315-317, which `python_candidates` (364-366) resolves to `pkg/__init__.py`) **and** to `pkg.name` (323-326). So `from mdtodo import storage` (a submodule import) is recorded as an import of `mdtodo/__init__.py`, which the planner assigned to a sibling unit (`app`). The graph's exemption is only for importers that are package roots (`graph.rs:91`, `is_package_root` 187-199); nothing exempts the importee.
- **mdtodo-full-r2 is a pure false positive.** Evidence: the run's `agents.jsonl` (mdtodo-full-r2, lines 5350-5356): the storage worker's diff changed `from mdtodo import storage` to `import mdtodo.storage as storage`, reasoning that "the AST parser will see `mdtodo.storage` rather than the parent package, so it should satisfy the checker". A repair call spent on import syntax; nothing about the code's dependencies changed.
- **calcx-full-r1/r2 are real but mis-explained.** The cli worker used `from calcx import evaluate` (the public API re-exported by `calcx/__init__.py`, which the planner gave to the evaluator unit; the cli worker's own notes: "importing `from calcx import evaluate` fails" before the sibling lands, calcx-full-r1 `agents.jsonl` lines 7143-7146). That is a true dependency of cli on engine, but the plan has no `depends_on` from cli to engine, so the gate sends the worker to "repair" a plan defect. The message does not say what to do.
- **calcx-full-r3 (eval imports parse) is a genuine module-boundary break**, correctly caught.
- The planner rule shown to workers contradicts the gate: `crates/tm-core/src/docs.rs:50` says imports "from package roots (`__init__`) ... are allowed", but the gate only exempts files that *are* package roots, not imports *of* them.
- Consequence for the benchmark claim "every contract run broke a module boundary, gates caught it, tests alone missed it in 2 of 3": at most 1 of the 4 flagged runs (calcx-full-r3) is an unambiguous boundary break; 1 (mdtodo r2) is a false positive; 2 (calcx r1/r2) are a plan gap (missing `depends_on`), not a worker that reached into a sibling's module. The extra tokens of the contracts condition include this wasted repair. This needs the maintainer's attention before any published numbers are final (section 7).

### 3.3 Steps
1. `languages.rs` `python_connections` (301-331): for `from <module> import <names>`, collect which names resolve to a submodule (`<module>.<name>` resolves to a file). Insert the module's own target (`pkg/__init__.py`) only if some imported name did **not** resolve to a submodule (i.e. it is a symbol read from the package). Plain `import pkg.sub` already resolves to `pkg/sub.py` first (`python_candidates` order) and needs no change. Keep relative imports (`level > 0`) the same logic.
2. `graph.rs:121-125`: when `to` is a package root (`is_package_root(to)`) append an actionable hint: "If `{from}` needs symbols the package re-exports, declare `depends_on: [{to_page}]` for page `{from_page}`, or import the defining module instead." (The worker then repairs the real cause instead of rewriting syntax.)
3. `docs.rs:50`: reword to "importing a package's submodules (`from pkg import sub`) is allowed; importing symbols re-exported from a sibling's package root needs a declared `depends_on`; a package root re-exporting other pages' modules belongs to an integration unit that `depends_on` all of them." Check that the same text is not duplicated in the planner prompt (grep `share code only through contracts` in `crates/tm-core` and `crates/tm-daemon/src/reply.rs`/`fixtures/`) and update every copy.
4. Optional, not in this commit (needs design): in `normalize_plan` (plan.rs), when a unit owns a package-root `__init__.py` that re-exports names also required by a sibling's contract acceptance test, add the missing `depends_on` automatically. Track as a follow-up issue only.

### 3.4 Tests
- `languages.rs` tests (near `python` tests / `connects_rust_python_go_and_the_other_languages` in graph.rs:585): (a) `from pkg import sub` where `pkg/sub.py` exists => edges contain `pkg/sub.py` and **not** `pkg/__init__.py`; (b) `from pkg import Symbol` where no `pkg/Symbol.py` => edge to `pkg/__init__.py`; (c) mixed `from pkg import sub, Symbol` => both; (d) `from . import sub` and `from .sub import x`.
- `graph.rs` test (next to `allows_declared_depends_on_earlier_phases_package_roots_and_integration_units`, line 447): a test file importing `from mdtodo import storage` across sibling pages produces **no** finding; `from calcx import evaluate` (symbol) produces a finding whose text contains the `depends_on` hint; declared `depends_on` still allows it.
- Regression on the real data: the pre-repair tree of the mdtodo-full-r2 run was not kept, so replay with a fixture copied into `crates/tm-verify/tests` (the 3 files: `mdtodo/__init__.py`, `mdtodo/storage.py`, `tests/test_storage.py` with `from mdtodo import storage`).
- Done: new tests green, `cargo test -p tm-verify`, clippy clean, and re-running the calcx and mdtodo benchmark cells later shows no `verify_failed` for submodule imports (the maintainer decides whether to re-run).

## 4. C3: contract mutation gate (latent; confirmed healthy in the benchmark runs, still a real gap)

### 4.1 What The benchmark runs show
Every finished "full" run recorded the mutation verdict `Caught` (each run's `.taskmaster/runs/current/mutation-cache.json`: calcx-full-r1/r2/r3 and mdtodo-full-r2 each one entry, `Caught`). So the gate works when the environment is healthy; the observed failures were not mutation-gate failures. Correction to my earlier plan: I had presented the mutation gate as the likely "contract log problem"; the real one is section 3. The gate gap below is still true in code and is the reason the CI test `gates::tests::mutation_gate_runs_in_isolated_temp_copy_with_project_test_command` fails on a bare runner.

### 4.2 Root causes (f30121d)
- `crates/tm-daemon/src/gates.rs:214-218` and `:229`: baseline failure, zero tests passed, or a mutated run with zero tests => `Inconclusive`; the baseline's stdout/stderr (e.g. `ModuleNotFoundError: No module named 'pytest'`) is discarded.
- `gates.rs:110-128 contract_mutation_sanity_cached` inserts every verdict, including `Inconclusive`, into `cache` (line 126); the key (`mutation_cache_key`, ~95-105) ignores environment health; `engine.rs` persists it (`save_mutation_cache`, after line 4695) => one run in a broken environment makes a contract unchecked for later runs while its files do not change.
- `gates.rs:497-528 mutation_test_command`: when the venv is missing it silently falls back to bare `python3` (the `is_missing_path` branch) with no check that pytest imports.
- `engine.rs:4617-4700 check_contract_mutations`: logs only `Vacuous` (4685-4692); `Err` is swallowed by `if let Ok(...)` (4673); the early `continue`s (no command, no targets, no stub, no owner) are silent.

### 4.3 Steps
1. `gates.rs`: add `contract_mutation_sanity_detailed(...) -> anyhow::Result<(MutationVerdict, Option<String>)>` returning the first stderr/stdout line (<= 200 chars) of the failing run; make `contract_mutation_sanity_with_env` a thin wrapper (no churn in the 3 existing asserts at 2177, 2448, 2496/2509).
2. `contract_mutation_sanity_cached`: `if verdict != MutationVerdict::Inconclusive { cache.insert(key, verdict) }`; return the reason.
3. `mutation_test_command`: in the bare-`python3` fallback, run `python3 -c "import pytest"` first; on failure return `None` and let the caller log "contract test `<path>` skipped: pytest is not available".
4. `engine.rs check_contract_mutations`: log `taskmaster: contract test {path} could not be checked ({reason})` for `Inconclusive`, log the `Err` arm, and log each early `continue` once per contract (`skipped: no non-test target built from it`, etc.). Also add one entry through the existing warning path (the one that records waived findings) so the run view shows it, not only stderr.

### 4.4 Tests
(1) baseline command `python3 -c "import nonexistent_mod_xyz"` => `Inconclusive` with reason containing "No module named"; (2) cached fn leaves the cache empty after Inconclusive and stores Caught/Vacuous; (3) engine unit test that an Inconclusive contract produces a log/warning entry; (4) the existing three mutation tests keep passing (they run where pytest exists).
Done: tests green; with pytest removed from PATH the log says why, and a second run re-checks instead of reusing the verdict.

## 5. C4: verify says "setup failed" with no reason

- Seen in 7 of the benchmark runs, all conditions (e.g. `verify: setup 0.3s failed, test 0.4s ok` in mdtodo-full-r2, calcx-full-r3, calcx-nocontracts-r1/r2): the step is `python -m pip install -q --no-build-isolation --no-deps -e .` (runtime.rs:~618-626, the stdlib-package-with-scripts branch). The run still merges because the tests pass, so a failing install-the-package step is neither fixed nor explained. I could not reproduce it (a `--dry-run` of the same command in a /tmp copy of mdtodo-full-r2 succeeds), so the stderr is the missing evidence. Suspect: the project is installed `-e` into the *shared cached venv* (`py-d1fba...`, same dep stamp for different projects and for the 3 concurrent conditions of one task), so concurrent editable installs of same-named packages race or conflict. The shared venv today has no editable entries, consistent with failed or cleaned-up installs.
- `crates/tm-daemon/src/checks.rs:181 report` already prints `reason` when `Timing.reason` is set; the setup step simply never fills it.
Steps: (1) where the setup step's `Timing` is built (engine.rs `verify_checks` near 5990-6040 and runtime.rs `run_steps`), set `reason` to the last non-empty stderr line (<= 200 chars); (2) log it once. (3) Reproduce on the box with the benchmark project to see the real error before deciding whether `-e .` into the shared venv must be avoided for cached venvs (`step_has_editable_install` already excludes editable installs from *caching*, but verify then installs into the cached one anyway); if confirmed, install the project into the run scratch (`--target` or a per-run overlay venv) instead of the shared venv. That second part is a follow-up unless the reproduction is trivial.
Tests: a `Timing` for a failing step carries the stderr line; `report()` shows it. Done: a deliberately failing setup step prints its reason in `verify:`.

## 6. Commit breakdown and push order (every push needs the maintainer's explicit okay)

Work on fresh worktrees from origin/main (never a worktree that a running benchmark uses). Normal merge commits only. No `.github/workflows` changes other than the single `ci.yml` env line in step 4 of section 1.2, which is a normal CI edit.

| Order | Branch (new) | Commits | Gate before push |
|---|---|---|---|
| 1 | `fix/sandbox-venv-link` | C1 (1 commit: sandbox.rs + engine.rs + tests) | `cargo test -p tm-harness -p tm-daemon`, clippy `-D warnings` |
| 2 | `fix/import-gate-pkg-init` | C2 (1 commit: languages.rs, graph.rs, docs.rs + tests) | `cargo test -p tm-verify -p tm-core`, clippy |
| 3 | `fix/gate-logging` | C3 and C4 (2 commits) | `cargo test -p tm-daemon`, clippy |
| 4 | `ci-fix` (existing, PR #19) | merge of origin/main; C6 commit; eval `default-run` commit; Python-skip commit; then merge PR #19 | PR run 4/4 green |
| 5 | none | one manual dispatch of Eval Regression Gate; delete stale local branches | gate green |

Rationale for the order: 1 unblocks Python workers now; 2 removes a false "contract failure" that costs a repair on most contracts-mode runs; 3 is observability; 4 turns CI green and makes everything above run under CI (and the new tests on 1-3 run under a green CI only after 4; until then run them locally). If the maintainer prefers fewer pushes, 1-3 can be merged into `ci-fix` as separate commits before the PR merge, with the same tests; the commit split above is the same either way. Land 4 first only if he wants green CI before any product fix.

## 7. Decisions

### Decided (recommended picks, with reason)
- **D1 Sandbox fix is separate from PR #19** (own branch, C1): it is product code with its own risk; CI repair should stay reviewable and not block it.
- **D2 venv allow-list: pyvenv.cfg + `bin/python` + under run dir, project/tree or the venv cache root**: closes the hostile-repo mount (`~/.ssh`) at no cost to normal use; a rejected path is logged, not silent.
- **D3 Update `fixes.spec.ts` text, not the UI**: the UI follows the no-pills rule; the test was stale.
- **D4 Do not cache `Inconclusive`; log every non-`Caught` mutation outcome**: it describes the environment, not the contract; silence hides unchecked contracts.
- **D5 Main's side on all 4 PR #19 conflicts**: main's versions are verified green (desktop, site e2e, menus) and PR #19's are older equivalents.
- **D6 Python-dependent tests: CI installs the packages and sets `TM_REQUIRE_PY_TESTS=1`; locally they skip with a clear reason**: CI can never silently skip, and contributors without Python docs tooling are not blocked.
- **D7 Eval gate: `default-run = "tm-daemon"` in `Cargo.toml`**: also fixes local `cargo run -p tm-daemon`; no workflow edit.
- **D8 Import gate: fix the false positive in the graph (C2) and add the `depends_on` hint; auto-adding `depends_on` in `normalize_plan` is a follow-up**: smallest change that removes wasted repairs without weakening the gate (real sibling imports still fail).
- **D9 Do not rebuild or touch the benchmark binary/worktree (the ablation worktree and its binary) while runs are going**: the fixes land on main only.

### Open: needs the maintainer
1. **Push approval** for each branch in section 6 (and for the manual eval-gate dispatch).
2. **Benchmark integrity:** 3 of the 4 flagged "full" runs were false positives or plan gaps rather than worker boundary breaks (section 3.2), and each cost a repair. Any claim that the gates caught a boundary break in every contracts run, or any token/time comparison with the no-contracts condition, needs one of: re-grading the full runs by hand, re-running the full cells on a build with C2, or reporting the finding with this caveat.

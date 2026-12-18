# Local run performance report

A small, local, standard-library-only report over Taskmaster's existing run
ledger logs. It shows per agent, harness, and model:

- calls, completed calls, failed calls, and unknown outcomes;
- total agent call time;
- input, output, cache-read, cache-write, and total tokens.

It reads only `.taskmaster/runs/<run>/ledger.jsonl` (one JSON object per agent
call, as defined by `LedgerEntry` in `crates/tm-core/src/ledger.rs`) and uses
the presence of `events.jsonl` to discover runs that have no ledger yet. It
never reads or prints prompts, transcripts (`agents.jsonl`), request files,
plans, or status files. It makes no network or telemetry calls.

Each ledger file is streamed once, line by line, into bounded aggregates.
Malformed lines are skipped and counted. Missing ledger files and missing or
invalid fields are reported explicitly as `unknown` (never guessed as zero).

## Usage

Run from a Taskmaster project directory:

```bash
python3 scripts/swarm/report.py
```

Or point at a project, a runs directory, and/or specific run ids:

```bash
python3 scripts/swarm/report.py --project /path/to/project
python3 scripts/swarm/report.py --runs-dir /path/to/project/.taskmaster/runs
python3 scripts/swarm/report.py --project /path/to/project --run current
python3 scripts/swarm/report.py --project /path/to/project --json
```

Options:

| Option | Meaning |
| --- | --- |
| `--project DIR` | Project whose `.taskmaster/runs` is read. Defaults to the current directory. |
| `--runs-dir DIR` | Directory containing run directories directly. Overrides `--project`. |
| `--run ID` | Limit to one or more runs. Repeatable. |
| `--json` | Print the same aggregate data as JSON (`null` means unknown). |

Exit codes: `0` when the report was produced, `2` for a missing runs directory,
an unknown run id, or invalid input.

## Example

```text
# Taskmaster local performance report

Runs: 2 (1 with ledger, 1 without)
Source: /project/.taskmaster/runs (ledger.jsonl streamed once; no prompts, transcripts, telemetry, or network)

| Agent | Harness | Model | Calls | Completed | Failed | Outcome unknown | Time | Input tokens | Output tokens | Cache read | Cache write | Total tokens |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| master | opencode | deepseek-v4.1 | 1 | 1 | 0 | 0 | 2.50s | 1,000 | 100 | 200 | 50 | 1,350 |
| page:home | codex | gpt-5 | 2 | 1 | 1 | 0 | 14.00s | 2,500 | 320 | 1,000 | 100 | 3,920 |
| **total** | | | 3 | 2 | 1 | 0 | 16.50s | 3,500 | 420 | 1,200 | 150 | 5,270 |

## Unknowns

- `run-beta` has no `ledger.jsonl`; per-agent/model completions, failures, timing, and tokens are unknown.
```

Agent labels follow Taskmaster's own ledger rules: `planner` without a page is
`master`, a page builder is `page:<id>` unless the record carries a split-unit
`agent`, and a page-scoped reviewer/verifier is `<role> page:<id>`. The model
column prefers `model_used`, then `model`, then `model_requested`.

## Tests

Fixture tests are offline and use only temporary directories and local files:

```bash
python3 -m unittest discover -s scripts/swarm -p 'test_*.py'
# or
python3 scripts/swarm/test_report.py
```

The fixture project under `scripts/swarm/fixtures/sample_project` includes a
normal multi-agent run, an events-only run with an unknown ledger, a partial
run with a malformed line and missing token field, a legacy row without a model,
and prompt-looking files that the report must never read or print.

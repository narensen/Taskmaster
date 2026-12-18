# Research experiment runner

A small local experiment runner built only from the Python standard library. It
executes an explicit argument vector (never through a shell), repeats it, enforces
a timeout, saves stdout and stderr separately, records git and dataset state,
and writes a JSON manifest plus a Markdown report.

## Run an experiment

Use `--` to separate runner options from the command argv:

```bash
python3 scripts/research/runner.py run \
  --name my-experiment \
  --out runs/my-experiment \
  --repeat 5 \
  --timeout 300 \
  --dataset data/train.jsonl \
  --dataset data/eval.jsonl \
  --cwd /path/to/project \
  -- python scripts/train.py --seed 7
```

Runner options for `run`:

| Option | Meaning |
| --- | --- |
| `--name NAME` | Name shown in the manifest and report. Defaults to the command basename. |
| `--out DIR` | Output directory. Must be absent or empty. Defaults to `experiments/<UTC timestamp>-<name>` in the current directory. |
| `--repeat N` | Number of repetitions (positive integer, default `1`). |
| `--timeout SECONDS` | Per-repetition timeout (positive number, default no timeout). On timeout the child process group is killed. |
| `--dataset PATH` | File to hash with SHA-256. Repeatable. Relative paths are resolved against `--cwd`. Datasets are validated and hashed before any repetition runs. |
| `--cwd DIR` | Working directory for the command and for git state (default `.`). |

The command is run without a shell. Arguments are passed exactly as supplied.

Runner exit codes: `0` when every repetition exited with status 0, `1` when any
repetition failed, timed out, or could not be launched (outputs are still
written), and `2` for invalid options or setup errors.

## Output

Each run writes into the output directory:

```text
manifest.json
report.md
repeat-01.stdout.txt
repeat-01.stderr.txt
repeat-02.stdout.txt
repeat-02.stderr.txt
...
```

`manifest.json` records:

- runner and schema version, experiment name, UTC start/finish timestamps,
  and total wall time;
- the exact argv, working directory, repeat count, and timeout;
- git commit, branch, dirty flag, and `git status --porcelain` captured at start;
- each user-specified dataset's path, byte size, and SHA-256;
- for each repetition: status (`ok`, `failed`, `timeout`, or `error`), exit code,
  timeout flag, duration in milliseconds, output filenames, and output sizes;
- summary counts and min/median/mean/max durations over successful repetitions.

`report.md` renders the same information as a readable report, including tables
for git state, datasets, summary statistics, and per-repeat results.

## Compare experiments

Build a Markdown comparison from two or more existing manifests:

```bash
python3 scripts/research/runner.py compare \
  --out runs/comparison.md \
  runs/baseline/manifest.json runs/candidate/manifest.json
```

Omit `--out` to print the comparison to stdout. The comparison includes git
commit and dirty state, success counts, successful-run timing statistics, the
commands, dataset hashes, and a warning when the same dataset path has different
hashes across experiments.

## Environment and secrets

The child process inherits the current environment, but the runner does **not**
snapshot or record any environment variables in `manifest.json` or `report.md`.
Keep secrets out of command-line arguments as well, because the explicit argv is
recorded for reproducibility. Captured stdout and stderr are whatever the command
itself prints.

## Tests

The tests are offline and use temporary directories and local Python commands:

```bash
python3 -m unittest discover -s scripts/research -p 'test_*.py'
# or
python3 scripts/research/test_runner.py
```

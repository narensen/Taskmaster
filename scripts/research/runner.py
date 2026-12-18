#!/usr/bin/env python3
"""Local experiment runner using only the Python standard library.

Runs an explicit argv (never through a shell) a fixed number of times, captures
stdout and stderr separately, records git state and dataset hashes, and writes a
JSON manifest plus a Markdown report. Environment variables are inherited by
the child process but are deliberately never recorded.
"""

from __future__ import annotations

import argparse
import datetime as _dt
import hashlib
import json
import math
import os
import platform
import re
import shlex
import shutil
import signal
import statistics
import subprocess
import sys
import time
from pathlib import Path
from typing import Any, Sequence

SCHEMA_VERSION = 1
HASH_CHUNK_SIZE = 1024 * 1024
ENVIRONMENT_NOTE = (
    "Environment variables are inherited by the command but are never "
    "recorded in the manifest or report."
)


class RunnerError(Exception):
    """A user-facing runner error."""


def utc_now() -> str:
    return (
        _dt.datetime.now(_dt.timezone.utc)
        .isoformat(timespec="milliseconds")
        .replace("+00:00", "Z")
    )


def positive_int(value: str) -> int:
    try:
        parsed = int(value)
    except ValueError as exc:
        raise argparse.ArgumentTypeError(f"expected an integer, got {value!r}") from exc
    if parsed < 1:
        raise argparse.ArgumentTypeError("must be at least 1")
    return parsed


def positive_float(value: str) -> float:
    try:
        parsed = float(value)
    except ValueError as exc:
        raise argparse.ArgumentTypeError(f"expected a number, got {value!r}") from exc
    if not math.isfinite(parsed) or parsed <= 0:
        raise argparse.ArgumentTypeError("must be greater than 0")
    return parsed


def sha256_file(path: Path) -> tuple[int, str]:
    digest = hashlib.sha256()
    total = 0
    with path.open("rb") as handle:
        while True:
            chunk = handle.read(HASH_CHUNK_SIZE)
            if not chunk:
                break
            total += len(chunk)
            digest.update(chunk)
    return total, digest.hexdigest()


def collect_datasets(paths: Sequence[str], base_dir: Path) -> list[dict[str, Any]]:
    records: list[dict[str, Any]] = []
    for raw in paths:
        path = Path(raw).expanduser()
        if not path.is_absolute():
            path = base_dir / path
        if not path.exists():
            raise RunnerError(f"dataset not found: {raw}")
        if not path.is_file():
            raise RunnerError(f"dataset is not a regular file: {raw}")
        try:
            size, digest = sha256_file(path)
        except OSError as exc:
            raise RunnerError(f"could not hash dataset {raw}: {exc}") from exc
        records.append({"path": raw, "bytes": size, "sha256": digest})
    return records


def collect_git(cwd: Path) -> dict[str, Any]:
    info: dict[str, Any] = {
        "available": False,
        "commit": None,
        "branch": None,
        "dirty": None,
        "status_porcelain": [],
    }
    git_exe = shutil.which("git")
    if not git_exe:
        info["error"] = "git executable not found"
        return info

    def run_git(*args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [git_exe, "-C", str(cwd), *args],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )

    try:
        head = run_git("rev-parse", "--verify", "HEAD")
        if head.returncode != 0:
            info["error"] = "not a git repository or repository has no commits"
            return info
        status = run_git("status", "--porcelain")
        if status.returncode != 0:
            info["error"] = "git status failed"
            return info
        branch = run_git("rev-parse", "--abbrev-ref", "HEAD")
        status_lines = status.stdout.splitlines()
        info.update(
            {
                "available": True,
                "commit": head.stdout.strip() or None,
                "branch": branch.stdout.strip() if branch.returncode == 0 else None,
                "dirty": bool(status_lines),
                "status_porcelain": status_lines,
            }
        )
    except (OSError, subprocess.SubprocessError) as exc:
        info["error"] = str(exc)
    return info


def _duration_stats(values: Sequence[float]) -> dict[str, Any]:
    if not values:
        return {
            "count": 0,
            "min_ms": None,
            "median_ms": None,
            "mean_ms": None,
            "max_ms": None,
        }
    return {
        "count": len(values),
        "min_ms": round(min(values), 3),
        "median_ms": round(statistics.median(values), 3),
        "mean_ms": round(statistics.mean(values), 3),
        "max_ms": round(max(values), 3),
    }


def _terminate_process_group(proc: subprocess.Popen[bytes]) -> None:
    if os.name == "posix":
        try:
            os.killpg(proc.pid, signal.SIGKILL)
            return
        except ProcessLookupError:
            return
        except OSError:
            pass
    try:
        proc.kill()
    except OSError:
        pass


def _run_once(
    command: Sequence[str],
    cwd: Path,
    timeout: float | None,
    stdout_path: Path,
    stderr_path: Path,
) -> dict[str, Any]:
    start_ns = time.perf_counter_ns()
    timed_out = False
    exit_code: int | None = None
    error: str | None = None

    with stdout_path.open("xb") as stdout_handle, stderr_path.open("xb") as stderr_handle:
        try:
            proc = subprocess.Popen(
                list(command),
                cwd=str(cwd),
                stdout=stdout_handle,
                stderr=stderr_handle,
                start_new_session=(os.name == "posix"),
            )
        except OSError as exc:
            error = str(exc)
            message = f"runner: failed to start command: {exc}\n"
            stderr_handle.write(message.encode("utf-8", errors="replace"))
        else:
            try:
                exit_code = proc.wait(timeout=timeout)
            except KeyboardInterrupt:
                _terminate_process_group(proc)
                proc.wait()
                raise
            except subprocess.TimeoutExpired:
                timed_out = True
                _terminate_process_group(proc)
                try:
                    exit_code = proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    exit_code = proc.wait()

    duration_ms = round((time.perf_counter_ns() - start_ns) / 1_000_000, 3)

    if error is not None:
        status = "error"
    elif timed_out:
        status = "timeout"
    elif exit_code == 0:
        status = "ok"
    else:
        status = "failed"

    record: dict[str, Any] = {
        "status": status,
        "exit_code": exit_code,
        "timed_out": timed_out,
        "duration_ms": duration_ms,
        "stdout_file": stdout_path.name,
        "stderr_file": stderr_path.name,
        "stdout_bytes": stdout_path.stat().st_size,
        "stderr_bytes": stderr_path.stat().st_size,
    }
    if error is not None:
        record["error"] = error
    return record


def _slugify(value: str) -> str:
    slug = re.sub(r"[^A-Za-z0-9._-]+", "-", value).strip("-._")
    return slug or "experiment"


def _markdown_cell(value: Any) -> str:
    if value is None:
        return "n/a"
    text = str(value)
    text = text.replace("\r\n", "\n").replace("\r", "\n")
    return text.replace("|", "\\|").replace("\n", "<br>")


def _code_block(text: str, language: str = "") -> str:
    longest = max((len(run) for run in re.findall(r"`+", text)), default=0)
    fence = "`" * max(3, longest + 1)
    return f"{fence}{language}\n{text}\n{fence}\n"


def _fmt_ms(value: Any) -> str:
    if value is None:
        return "n/a"
    if isinstance(value, (int, float)):
        return f"{value:.3f}"
    return str(value)


def render_run_report(manifest: dict[str, Any]) -> str:
    command = manifest["command"]
    git = manifest["git"]
    summary = manifest["summary"]
    repeats = manifest["repeats"]
    datasets = manifest["datasets"]
    stats = summary["successful_duration_ms"]

    lines: list[str] = []
    lines.append(f"# Experiment report: {manifest['name']}")
    lines.append("")
    lines.append(f"- **Started:** {manifest['started_at']}")
    lines.append(f"- **Finished:** {manifest['finished_at']}")
    lines.append(f"- **Total wall time:** {_fmt_ms(manifest['wall_duration_ms'])} ms")
    timeout_text = (
        f"{command['timeout_seconds']} s"
        if command.get("timeout_seconds") is not None
        else "none"
    )
    lines.append(f"- **Repeats:** {command['repeat']}")
    lines.append(f"- **Timeout per repeat:** {timeout_text}")
    lines.append(f"- **Working directory:** `{command['cwd']}`")
    lines.append(f"- **Environment:** not recorded. {ENVIRONMENT_NOTE}")
    lines.append("")

    lines.append("## Command")
    lines.append("")
    lines.append(_code_block(shlex.join(command["argv"]), "text").rstrip())
    lines.append("")

    lines.append("## Git")
    lines.append("")
    if git.get("available"):
        lines.append("| Field | Value |")
        lines.append("| --- | --- |")
        lines.append(f"| Commit | `{_markdown_cell(git['commit'])}` |")
        lines.append(f"| Branch | `{_markdown_cell(git['branch'])}` |")
        lines.append(f"| Dirty | {'yes' if git['dirty'] else 'no'} |")
        lines.append("")
        if git["status_porcelain"]:
            lines.append("Porcelain status at run start:")
            lines.append("")
            lines.append(_code_block("\n".join(git["status_porcelain"]), "text").rstrip())
            lines.append("")
    else:
        reason = git.get("error") or "git state unavailable"
        lines.append(f"Git state unavailable: {reason}.")
        lines.append("")

    lines.append("## Datasets")
    lines.append("")
    if datasets:
        lines.append("| Path | Bytes | SHA-256 |")
        lines.append("| --- | ---: | --- |")
        for dataset in datasets:
            lines.append(
                "| `{}` | {} | `{}` |".format(
                    _markdown_cell(dataset["path"]),
                    dataset["bytes"],
                    _markdown_cell(dataset["sha256"]),
                )
            )
    else:
        lines.append("No datasets were specified.")
    lines.append("")

    lines.append("## Summary")
    lines.append("")
    lines.append("| Metric | Value |")
    lines.append("| --- | ---: |")
    lines.append(f"| Repeats | {summary['repeats']} |")
    lines.append(f"| Succeeded | {summary['succeeded']} |")
    lines.append(f"| Failed | {summary['failed']} |")
    lines.append(f"| Timed out | {summary['timed_out']} |")
    lines.append(f"| Launch errors | {summary['errors']} |")
    lines.append("")
    lines.append("Successful repeat duration:")
    lines.append("")
    lines.append("| Statistic | Duration (ms) |")
    lines.append("| --- | ---: |")
    lines.append(f"| Count | {stats['count']} |")
    lines.append(f"| Min | {_fmt_ms(stats['min_ms'])} |")
    lines.append(f"| Median | {_fmt_ms(stats['median_ms'])} |")
    lines.append(f"| Mean | {_fmt_ms(stats['mean_ms'])} |")
    lines.append(f"| Max | {_fmt_ms(stats['max_ms'])} |")
    lines.append("")

    lines.append("## Repeats")
    lines.append("")
    lines.append(
        "| # | Status | Exit code | Timed out | Duration (ms) | "
        "Stdout | Stderr |"
    )
    lines.append("| ---: | --- | ---: | --- | ---: | --- | --- |")
    for repeat in repeats:
        exit_code = repeat["exit_code"]
        lines.append(
            "| {} | {} | {} | {} | {} | `{}` ({} B) | `{}` ({} B) |".format(
                repeat["index"],
                repeat["status"],
                "n/a" if exit_code is None else exit_code,
                "yes" if repeat["timed_out"] else "no",
                _fmt_ms(repeat["duration_ms"]),
                repeat["stdout_file"],
                repeat["stdout_bytes"],
                repeat["stderr_file"],
                repeat["stderr_bytes"],
            )
        )
    lines.append("")
    for repeat in repeats:
        if repeat.get("error"):
            lines.append(f"- Repeat {repeat['index']} launch error: {repeat['error']}")
    if any(repeat.get("error") for repeat in repeats):
        lines.append("")
    return "\n".join(lines)


def _cmd_run(argv: Sequence[str]) -> int:
    parser = argparse.ArgumentParser(
        prog="runner.py run",
        description=(
            "Run an explicit command argv repeatedly and write manifest.json "
            "and report.md. Use '--' before the command argv."
        ),
    )
    parser.add_argument("--name", help="Human-readable experiment name")
    parser.add_argument(
        "--out",
        metavar="DIR",
        help=(
            "Output directory (default: experiments/<timestamp>-<name> relative "
            "to the current directory)"
        ),
    )
    parser.add_argument(
        "--repeat",
        type=positive_int,
        default=1,
        metavar="N",
        help="Number of repetitions (default: 1)",
    )
    parser.add_argument(
        "--timeout",
        type=positive_float,
        default=None,
        metavar="SECONDS",
        help="Timeout per repetition in seconds (default: none)",
    )
    parser.add_argument(
        "--cwd",
        default=".",
        metavar="DIR",
        help="Working directory for the command and git status (default: .)",
    )
    parser.add_argument(
        "--dataset",
        action="append",
        default=[],
        metavar="PATH",
        help=(
            "Dataset file to hash with SHA-256; repeatable. Relative paths are "
            "resolved against --cwd."
        ),
    )

    raw_argv = list(argv)
    if raw_argv in (["-h"], ["--help"]):
        parser.print_help()
        return 0
    if "--" not in raw_argv:
        parser.error("missing '--' before the command argv")
    separator = raw_argv.index("--")
    option_args = raw_argv[:separator]
    command = raw_argv[separator + 1 :]
    if not command:
        parser.error("command argv after '--' is empty")
    args = parser.parse_args(option_args)

    try:
        cwd_path = Path(args.cwd).expanduser().resolve()
        if not cwd_path.is_dir():
            raise RunnerError(f"working directory not found: {args.cwd}")

        default_name = Path(command[0]).name or "experiment"
        name = (args.name.strip() if args.name else default_name) or "experiment"
        timestamp = _dt.datetime.now(_dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")

        if args.out:
            out_dir = Path(args.out).expanduser()
        else:
            out_dir = Path("experiments") / f"{timestamp}-{_slugify(name)}"

        if out_dir.exists():
            if not out_dir.is_dir():
                raise RunnerError(f"output path is not a directory: {out_dir}")
            if any(out_dir.iterdir()):
                raise RunnerError(f"output directory is not empty: {out_dir}")

        datasets = collect_datasets(args.dataset, cwd_path)
        git_info = collect_git(cwd_path)

        try:
            out_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
        except OSError as exc:
            raise RunnerError(f"could not create output directory {out_dir}: {exc}") from exc

        started_at = utc_now()
        wall_start_ns = time.perf_counter_ns()
        width = max(2, len(str(args.repeat)))
        repeats: list[dict[str, Any]] = []
        for index in range(1, args.repeat + 1):
            stdout_path = out_dir / f"repeat-{index:0{width}d}.stdout.txt"
            stderr_path = out_dir / f"repeat-{index:0{width}d}.stderr.txt"
            record = _run_once(
                command=command,
                cwd=cwd_path,
                timeout=args.timeout,
                stdout_path=stdout_path,
                stderr_path=stderr_path,
            )
            # Keep index first in the serialized repeat object for readability.
            repeats.append({"index": index, **record})
        wall_duration_ms = round((time.perf_counter_ns() - wall_start_ns) / 1_000_000, 3)
        finished_at = utc_now()

        successful_durations = [
            repeat["duration_ms"] for repeat in repeats if repeat["status"] == "ok"
        ]
        summary = {
            "repeats": len(repeats),
            "succeeded": sum(1 for repeat in repeats if repeat["status"] == "ok"),
            "failed": sum(1 for repeat in repeats if repeat["status"] == "failed"),
            "timed_out": sum(1 for repeat in repeats if repeat["status"] == "timeout"),
            "errors": sum(1 for repeat in repeats if repeat["status"] == "error"),
            "wall_duration_ms": wall_duration_ms,
            "successful_duration_ms": _duration_stats(successful_durations),
        }

        manifest: dict[str, Any] = {
            "schema_version": SCHEMA_VERSION,
            "name": name,
            "started_at": started_at,
            "finished_at": finished_at,
            "wall_duration_ms": wall_duration_ms,
            "runner": {
                "name": "taskmaster-research-runner",
                "python": platform.python_version(),
                "platform": platform.platform(),
            },
            "command": {
                "argv": list(command),
                "cwd": str(cwd_path),
                "repeat": args.repeat,
                "timeout_seconds": args.timeout,
            },
            "git": git_info,
            "datasets": datasets,
            "environment": {"recorded": False, "note": ENVIRONMENT_NOTE},
            "repeats": repeats,
            "summary": summary,
        }

        manifest_path = out_dir / "manifest.json"
        report_path = out_dir / "report.md"
        try:
            manifest_path.write_text(
                json.dumps(manifest, indent=2, ensure_ascii=False) + "\n",
                encoding="utf-8",
            )
            report_path.write_text(render_run_report(manifest), encoding="utf-8")
        except OSError as exc:
            raise RunnerError(f"could not write outputs in {out_dir}: {exc}") from exc
    except KeyboardInterrupt:
        print("Experiment interrupted.", file=sys.stderr)
        return 130
    except (OSError, RunnerError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2

    print(f"Manifest: {manifest_path}")
    print(f"Report: {report_path}")
    failed = summary["succeeded"] != summary["repeats"]
    return 1 if failed else 0


def _load_manifest(path: Path) -> dict[str, Any]:
    try:
        text = path.read_text(encoding="utf-8")
    except OSError as exc:
        raise RunnerError(f"could not read manifest {path}: {exc}") from exc
    try:
        data = json.loads(text)
    except json.JSONDecodeError as exc:
        raise RunnerError(f"invalid JSON in {path}: {exc}") from exc
    if not isinstance(data, dict):
        raise RunnerError(f"manifest {path} is not a JSON object")
    if data.get("schema_version") != SCHEMA_VERSION:
        raise RunnerError(
            f"unsupported manifest schema version in {path}: "
            f"{data.get('schema_version')!r}"
        )
    for key in ("name", "command", "git", "datasets", "repeats", "summary"):
        if key not in data:
            raise RunnerError(f"manifest {path} is missing required field {key!r}")
    return data


def render_comparison(entries: Sequence[tuple[Path, dict[str, Any]]]) -> str:
    lines: list[str] = ["# Experiment comparison", ""]
    lines.append(
        "| Experiment | Git commit | Dirty | OK/Total | Timed out | "
        "Median (ms) | Min (ms) | Max (ms) |"
    )
    lines.append("| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |")
    for source, manifest in entries:
        name = manifest.get("name") or source.parent.name or str(source)
        git = manifest["git"]
        summary = manifest["summary"]
        stats = summary.get("successful_duration_ms") or {}
        commit = git.get("commit")
        commit_text = f"`{_markdown_cell(commit[:12])}`" if commit else "n/a"
        if git.get("available"):
            dirty = "yes" if git.get("dirty") else "no"
        else:
            dirty = "n/a"
        lines.append(
            "| {} | {} | {} | {}/{} | {} | {} | {} | {} |".format(
                _markdown_cell(name),
                commit_text,
                dirty,
                summary.get("succeeded", 0),
                summary.get("repeats", len(manifest["repeats"])),
                summary.get("timed_out", 0),
                _fmt_ms(stats.get("median_ms")),
                _fmt_ms(stats.get("min_ms")),
                _fmt_ms(stats.get("max_ms")),
            )
        )
    lines.append("")

    lines.append("## Commands")
    lines.append("")
    for source, manifest in entries:
        name = manifest.get("name") or source.parent.name or str(source)
        argv = manifest["command"].get("argv", [])
        timeout = manifest["command"].get("timeout_seconds")
        repeat = manifest["command"].get("repeat")
        lines.append(f"### {name}")
        lines.append("")
        lines.append(
            f"- Source: `{source}`"
        )
        lines.append(
            f"- Repeats: {repeat}; timeout: "
            f"{'none' if timeout is None else f'{timeout} s'}"
        )
        lines.append("")
        lines.append(_code_block(shlex.join(argv), "text").rstrip())
        lines.append("")

    lines.append("## Datasets")
    lines.append("")
    dataset_rows: list[tuple[str, dict[str, Any]]] = []
    hashes_by_path: dict[str, set[str]] = {}
    for source, manifest in entries:
        name = manifest.get("name") or source.parent.name or str(source)
        for dataset in manifest.get("datasets", []):
            dataset_rows.append((str(name), dataset))
            hashes_by_path.setdefault(dataset["path"], set()).add(dataset["sha256"])
    if dataset_rows:
        lines.append("| Experiment | Path | Bytes | SHA-256 |")
        lines.append("| --- | --- | ---: | --- |")
        for name, dataset in dataset_rows:
            lines.append(
                "| {} | `{}` | {} | `{}` |".format(
                    _markdown_cell(name),
                    _markdown_cell(dataset["path"]),
                    dataset["bytes"],
                    _markdown_cell(dataset["sha256"]),
                )
            )
        lines.append("")
        mismatches = [path for path, hashes in hashes_by_path.items() if len(hashes) > 1]
        if mismatches:
            lines.append("Dataset hash differences across experiments:")
            lines.append("")
            for path in mismatches:
                lines.append(f"- `{path}`")
            lines.append("")
    else:
        lines.append("No datasets were specified in these manifests.")
        lines.append("")
    return "\n".join(lines)


def _cmd_compare(argv: Sequence[str]) -> int:
    parser = argparse.ArgumentParser(
        prog="runner.py compare",
        description="Render a Markdown comparison report from manifest.json files.",
    )
    parser.add_argument(
        "--out",
        metavar="FILE",
        help="Write the Markdown report to FILE instead of stdout",
    )
    parser.add_argument("manifests", nargs="+", metavar="MANIFEST")
    args = parser.parse_args(argv)

    try:
        entries: list[tuple[Path, dict[str, Any]]] = []
        for raw in args.manifests:
            source = Path(raw).expanduser()
            entries.append((source, _load_manifest(source)))
        markdown = render_comparison(entries)
        if args.out:
            try:
                Path(args.out).expanduser().write_text(markdown, encoding="utf-8")
            except OSError as exc:
                raise RunnerError(
                    f"could not write comparison report {args.out}: {exc}"
                ) from exc
    except RunnerError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2

    if args.out:
        print(f"Comparison: {args.out}")
    else:
        sys.stdout.write(markdown)
    return 0


TOP_HELP = """usage: runner.py <command> [options]

Local experiment runner (Python standard library only).

commands:
  run      Run a command repeatedly and write manifest.json and report.md
  compare  Build a Markdown comparison from existing manifest.json files

Run 'runner.py run --help' or 'runner.py compare --help' for details.
"""


def main(argv: Sequence[str] | None = None) -> int:
    raw_argv = list(sys.argv[1:] if argv is None else argv)
    if not raw_argv:
        print(TOP_HELP, file=sys.stderr)
        return 2
    command = raw_argv[0]
    if command in ("-h", "--help"):
        print(TOP_HELP)
        return 0
    if command == "run":
        return _cmd_run(raw_argv[1:])
    if command == "compare":
        return _cmd_compare(raw_argv[1:])
    print(f"error: unknown command: {command}\n\n{TOP_HELP}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())

#!/usr/bin/env python3
"""Concise local performance report for Taskmaster runs.

Reads only the repository-defined run records under `.taskmaster/runs/<id>/`:
`ledger.jsonl` (one agent call per line) and, for run discovery only, the
existence of `events.jsonl`. It never reads transcripts, requests, plans,
status files, or prompt content, and it makes no network or telemetry calls.

Each ledger file is streamed once, line by line, into per-(agent, harness,
model) aggregates so memory stays bounded by the number of groups rather than
the number of calls.
"""

from __future__ import annotations

import argparse
import json
import math
import sys
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Iterable, Iterator

SCHEMA_VERSION = 1
BUILDER_ROLES = {"worker", "mid", "master"}
TOKEN_FIELDS = ("input", "output", "cache_read", "cache_write")
# `cache_read` and `cache_write` have `#[serde(default)]` in LedgerEntry, so an
# absent field is a known zero. Input and output are required; if missing in a
# partial record they are unknown, not zero.
DEFAULT_ZERO_TOKEN_FIELDS = {"cache_read", "cache_write"}


class ReportError(Exception):
    """A user-facing setup or input error."""


@dataclass
class Metric:
    value: int | float = 0
    known: int = 0
    unknown: int = 0

    def add_number(self, raw: Any, *, integer: bool = False) -> None:
        if integer:
            ok = isinstance(raw, int) and not isinstance(raw, bool) and raw >= 0
        else:
            ok = (
                isinstance(raw, (int, float))
                and not isinstance(raw, bool)
                and math.isfinite(float(raw))
                and raw >= 0
            )
        if ok:
            self.value += raw
            self.known += 1
        else:
            self.unknown += 1

    def extend(self, other: "Metric") -> None:
        self.value += other.value
        self.known += other.known
        self.unknown += other.unknown

    def as_dict(self) -> dict[str, Any]:
        return {
            "value": self.value if self.known else None,
            "known": self.known,
            "unknown": self.unknown,
        }


@dataclass
class Group:
    calls: int = 0
    completed: int = 0
    failed: int = 0
    outcome_unknown: int = 0
    seconds: Metric = field(default_factory=Metric)
    tokens: dict[str, Metric] = field(
        default_factory=lambda: {name: Metric() for name in TOKEN_FIELDS}
    )
    total_tokens: Metric = field(default_factory=Metric)

    def add(self, entry: dict[str, Any]) -> dict[str, bool]:
        """Add one ledger record and return which fields were unknown."""
        self.calls += 1
        outcome = entry.get("ok")
        outcome_known = isinstance(outcome, bool)
        if outcome is True:
            self.completed += 1
        elif outcome is False:
            self.failed += 1
        else:
            self.outcome_unknown += 1

        seconds = entry.get("seconds")
        seconds_known = (
            isinstance(seconds, (int, float))
            and not isinstance(seconds, bool)
            and math.isfinite(float(seconds))
            and seconds >= 0
        )
        self.seconds.add_number(seconds)

        row_tokens: dict[str, int] = {}
        row_tokens_known = True
        for name in TOKEN_FIELDS:
            if name in entry:
                raw = entry[name]
            elif name in DEFAULT_ZERO_TOKEN_FIELDS:
                raw = 0
            else:
                raw = None
            self.tokens[name].add_number(raw, integer=True)
            if isinstance(raw, int) and not isinstance(raw, bool) and raw >= 0:
                row_tokens[name] = raw
            else:
                row_tokens_known = False
        if row_tokens_known:
            self.total_tokens.add_number(sum(row_tokens.values()), integer=True)
        else:
            self.total_tokens.add_number(None, integer=True)
        return {
            "outcome": not outcome_known,
            "timing": not seconds_known,
            "tokens": not row_tokens_known,
        }

    def extend(self, other: "Group") -> None:
        self.calls += other.calls
        self.completed += other.completed
        self.failed += other.failed
        self.outcome_unknown += other.outcome_unknown
        self.seconds.extend(other.seconds)
        for name in TOKEN_FIELDS:
            self.tokens[name].extend(other.tokens[name])
        self.total_tokens.extend(other.total_tokens)

    def as_dict(self, agent: str | None, harness: str | None, model: str | None) -> dict[str, Any]:
        return {
            "agent": agent,
            "harness": harness,
            "model": model,
            "calls": self.calls,
            "completed": self.completed,
            "failed": self.failed,
            "outcome_unknown": self.outcome_unknown,
            "seconds": self.seconds.as_dict(),
            "input_tokens": self.tokens["input"].as_dict(),
            "output_tokens": self.tokens["output"].as_dict(),
            "cache_read_tokens": self.tokens["cache_read"].as_dict(),
            "cache_write_tokens": self.tokens["cache_write"].as_dict(),
            "total_tokens": self.total_tokens.as_dict(),
        }


def agent_label(entry: dict[str, Any]) -> str:
    """Mirror `LedgerEntry::agent()` from crates/tm-core/src/ledger.rs."""
    role = entry.get("role") if isinstance(entry.get("role"), str) else None
    role = role.strip() if role else None
    raw_page = entry.get("page")
    page = raw_page.strip() if isinstance(raw_page, str) and raw_page.strip() else None
    raw_agent = entry.get("agent")
    agent = raw_agent.strip() if isinstance(raw_agent, str) and raw_agent.strip() else None

    if agent and role in BUILDER_ROLES and page is not None:
        return agent
    if page is not None:
        if role in BUILDER_ROLES:
            return f"page:{page}"
        return f"{role or 'unknown'} page:{page}"
    if role == "planner":
        return "master"
    return role or "unknown"


def text_field(entry: dict[str, Any], *names: str) -> str | None:
    for name in names:
        value = entry.get(name)
        if isinstance(value, str) and value.strip():
            return value.strip()
    return None


def model_label(entry: dict[str, Any]) -> str | None:
    # Prefer the model actually used, matching telemetry.rs, then the recorded
    # requested model on older rows that have no `model_used`.
    return text_field(entry, "model_used", "model", "model_requested")


def iter_ledger(path: Path, stats: dict[str, int]) -> Iterator[dict[str, Any]]:
    """Yield ledger objects from one file in a single streaming pass."""
    with path.open("r", encoding="utf-8", errors="replace") as handle:
        for line in handle:
            stripped = line.strip()
            if not stripped:
                continue
            try:
                parsed = json.loads(stripped)
            except json.JSONDecodeError:
                stats["malformed_lines"] += 1
                continue
            if not isinstance(parsed, dict):
                stats["malformed_lines"] += 1
                continue
            yield parsed


def resolve_runs_dir(project: str | None, runs_dir: str | None) -> Path:
    if runs_dir:
        path = Path(runs_dir).expanduser()
    else:
        base = Path(project).expanduser() if project else Path.cwd()
        path = base / ".taskmaster" / "runs"
    if not path.is_dir():
        raise ReportError(f"runs directory not found: {path}")
    return path


def select_runs(runs_root: Path, requested: Iterable[str] | None) -> list[tuple[str, Path, bool, bool]]:
    """Return (run id, directory, has_ledger, has_events) for matching runs."""
    entries = sorted(p for p in runs_root.iterdir() if not p.is_symlink() and p.is_dir())
    by_id = {p.name: p for p in entries}
    if requested:
        ids: list[str] = []
        for run_id in requested:
            if not run_id or run_id in {".", ".."} or "/" in run_id or "\\" in run_id:
                raise ReportError(f"invalid run id: {run_id!r}")
            if run_id not in by_id:
                raise ReportError(f"run not found: {run_id}")
            if run_id not in ids:
                ids.append(run_id)
        selected = [(run_id, by_id[run_id]) for run_id in ids]
    else:
        selected = [(p.name, p) for p in entries]

    out: list[tuple[str, Path, bool, bool]] = []
    for run_id, run_path in selected:
        ledger = run_path / "ledger.jsonl"
        has_ledger = not ledger.is_symlink() and ledger.is_file()
        has_events = (run_path / "events.jsonl").is_file()
        if not has_ledger and not has_events:
            if requested:
                raise ReportError(f"run {run_id!r} has no ledger.jsonl or events.jsonl")
            continue
        out.append((run_id, run_path, has_ledger, has_events))
    return out


def build_report(
    project: str | None = None,
    runs_dir: str | None = None,
    run_ids: Iterable[str] | None = None,
) -> dict[str, Any]:
    runs_root = resolve_runs_dir(project, runs_dir)
    selected = select_runs(runs_root, run_ids)
    if not selected:
        raise ReportError(f"no runs with ledger.jsonl or events.jsonl under {runs_root}")

    groups: dict[tuple[str | None, str | None, str | None], Group] = {}
    stats = {"malformed_lines": 0}
    runs: list[dict[str, Any]] = []
    missing_ledger: list[str] = []
    empty_ledgers: list[str] = []
    unknown_fields = {"model": 0, "outcome": 0, "timing": 0, "tokens": 0}

    for run_id, run_path, has_ledger, has_events in selected:
        run_stats = {"malformed_lines": 0}
        rows_for_run = 0
        if has_ledger:
            for entry in iter_ledger(run_path / "ledger.jsonl", run_stats):
                rows_for_run += 1
                agent = agent_label(entry)
                harness = text_field(entry, "harness")
                model = model_label(entry)
                if model is None:
                    unknown_fields["model"] += 1
                key = (agent, harness, model)
                row = groups.get(key)
                if row is None:
                    row = Group()
                    groups[key] = row
                flags = row.add(entry)
                if flags["outcome"]:
                    unknown_fields["outcome"] += 1
                if flags["timing"]:
                    unknown_fields["timing"] += 1
                if flags["tokens"]:
                    unknown_fields["tokens"] += 1
        if not has_ledger:
            missing_ledger.append(run_id)
        elif rows_for_run == 0:
            empty_ledgers.append(run_id)
        stats["malformed_lines"] += run_stats["malformed_lines"]
        runs.append(
            {
                "id": run_id,
                "ledger": "present" if has_ledger else "missing",
                "events": "present" if has_events else "missing",
                "calls": rows_for_run,
                "malformed_lines": run_stats["malformed_lines"],
            }
        )

    totals = Group()
    for group in groups.values():
        totals.extend(group)
    ordered_rows = [
        group.as_dict(*key)
        for key, group in sorted(
            groups.items(),
            key=lambda item: tuple((part or "") for part in item[0]),
        )
    ]
    return {
        "schema_version": SCHEMA_VERSION,
        "source": str(runs_root),
        "runs": runs,
        "rows": ordered_rows,
        "totals": totals.as_dict(None, None, None),
        "unknowns": {
            "missing_ledger_runs": missing_ledger,
            "empty_ledger_runs": empty_ledgers,
            "malformed_lines": stats["malformed_lines"],
            "fields": unknown_fields,
        },
    }


def fmt_int(value: float) -> str:
    if isinstance(value, int) or value.is_integer():
        return f"{int(value):,}"
    return f"{value:,.2f}"


def fmt_cell(metric: dict[str, Any], *, kind: str) -> str:
    value = metric["value"]
    unknown = metric["unknown"]
    if value is None:
        return "unknown"
    if kind == "seconds":
        text = f"{value:.2f}s"
    else:
        text = fmt_int(value)
    if unknown:
        return f"{text} (+{unknown} unknown)"
    return text


def render_markdown(report: dict[str, Any]) -> str:
    runs = report["runs"]
    with_ledger = sum(1 for run in runs if run["ledger"] == "present")
    lines = [
        "# Taskmaster local performance report",
        "",
        f"Runs: {len(runs)} ({with_ledger} with ledger, {len(runs) - with_ledger} without)",
        f"Source: {report['source']} (ledger.jsonl streamed once; no prompts, transcripts, telemetry, or network)",
        "",
        "| Agent | Harness | Model | Calls | Completed | Failed | Outcome unknown | Time | Input tokens | Output tokens | Cache read | Cache write | Total tokens |",
        "| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for row in report["rows"]:
        lines.append(
            "| {agent} | {harness} | {model} | {calls} | {completed} | {failed} | {outcome_unknown} | {time} | {input} | {output} | {cache_read} | {cache_write} | {total} |".format(
                agent=row["agent"] or "unknown",
                harness=row["harness"] or "unknown",
                model=row["model"] or "unknown",
                calls=row["calls"],
                completed=row["completed"],
                failed=row["failed"],
                outcome_unknown=row["outcome_unknown"],
                time=fmt_cell(row["seconds"], kind="seconds"),
                input=fmt_cell(row["input_tokens"], kind="tokens"),
                output=fmt_cell(row["output_tokens"], kind="tokens"),
                cache_read=fmt_cell(row["cache_read_tokens"], kind="tokens"),
                cache_write=fmt_cell(row["cache_write_tokens"], kind="tokens"),
                total=fmt_cell(row["total_tokens"], kind="tokens"),
            )
        )
    total = report["totals"]
    lines.append(
        "| **total** | | | {calls} | {completed} | {failed} | {outcome_unknown} | {time} | {input} | {output} | {cache_read} | {cache_write} | {total} |".format(
            calls=total["calls"],
            completed=total["completed"],
            failed=total["failed"],
            outcome_unknown=total["outcome_unknown"],
            time=fmt_cell(total["seconds"], kind="seconds"),
            input=fmt_cell(total["input_tokens"], kind="tokens"),
            output=fmt_cell(total["output_tokens"], kind="tokens"),
            cache_read=fmt_cell(total["cache_read_tokens"], kind="tokens"),
            cache_write=fmt_cell(total["cache_write_tokens"], kind="tokens"),
            total=fmt_cell(total["total_tokens"], kind="tokens"),
        )
    )

    unknowns = report["unknowns"]
    notes: list[str] = []
    for run_id in unknowns["missing_ledger_runs"]:
        notes.append(
            f"`{run_id}` has no `ledger.jsonl`; per-agent/model completions, failures, timing, and tokens are unknown."
        )
    for run_id in unknowns["empty_ledger_runs"]:
        notes.append(f"`{run_id}` has an empty/unusable `ledger.jsonl`; per-agent/model metrics are unknown.")
    if unknowns["malformed_lines"]:
        notes.append(f"{unknowns['malformed_lines']} malformed ledger line(s) skipped.")
    fields = unknowns["fields"]
    field_bits = [
        f"{name}={count}"
        for name, count in fields.items()
        if count
    ]
    if field_bits:
        notes.append("Ledger records with unknown fields: " + ", ".join(field_bits) + ".")
    if notes:
        lines.append("")
        lines.append("## Unknowns")
        lines.append("")
        lines.extend(f"- {note}" for note in notes)
    return "\n".join(lines) + "\n"


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Concise local Taskmaster performance report from run ledger logs.",
    )
    parser.add_argument(
        "--project",
        help="Taskmaster project directory (reads .taskmaster/runs). Defaults to the current directory.",
    )
    parser.add_argument(
        "--runs-dir",
        help="Directory containing run directories directly (overrides --project).",
    )
    parser.add_argument(
        "--run",
        action="append",
        dest="run_ids",
        metavar="ID",
        help="Limit the report to one or more run ids. Repeatable.",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="Emit the aggregated report as JSON instead of a Markdown table.",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        report = build_report(args.project, args.runs_dir, args.run_ids)
    except ReportError as exc:
        print(f"report: {exc}", file=sys.stderr)
        return 2
    if args.json:
        print(json.dumps(report, indent=2, sort_keys=False))
    else:
        print(render_markdown(report), end="")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

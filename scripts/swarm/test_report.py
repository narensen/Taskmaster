#!/usr/bin/env python3
"""Offline tests for scripts/swarm/report.py."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPORT = HERE / "report.py"
FIXTURE_PROJECT = HERE / "fixtures" / "sample_project"

sys.path.insert(0, str(HERE))
import report as report_module  # noqa: E402


class ReportTests(unittest.TestCase):
    def run_cli(self, *args: str, cwd: Path | None = None) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, str(REPORT), *args],
            cwd=str(cwd or FIXTURE_PROJECT),
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )

    def test_large_token_totals_remain_exact(self) -> None:
        group = report_module.Group()
        group.add({"input": 2**53, "output": 1})
        group.add({"input": 2, "output": 0})
        self.assertEqual(group.total_tokens.value, 2**53 + 3)

    def test_symlinked_ledger_is_not_read(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            run = Path(tmp) / "example"
            run.mkdir()
            (run / "events.jsonl").touch()
            (run / "agents.jsonl").write_text('{"model":"private"}')
            (run / "ledger.jsonl").symlink_to("agents.jsonl")
            result = report_module.build_report(runs_dir=tmp)
            self.assertEqual(result["rows"], [])

    def test_fixture_report_aggregates_agents_models_and_marks_unknowns(self) -> None:
        result = self.run_cli("--project", str(FIXTURE_PROJECT))
        self.assertEqual(result.returncode, 0, result.stderr)
        text = result.stdout

        self.assertIn("Runs: 3 (2 with ledger, 1 without)", text)
        self.assertIn(
            "| master | opencode | deepseek-v4.1 | 1 | 1 | 0 | 0 | 2.50s | 1,000 | 100 | 200 | 50 | 1,350 |",
            text,
        )
        self.assertIn(
            "| page:about | antigravity | unknown | 1 | 1 | 0 | 0 | 1.50s | 300 | 100 | 0 | 0 | 400 |",
            text,
        )
        self.assertIn(
            "| page:home | codex | gpt-5 | 2 | 1 | 1 | 0 | 14.00s | 2,500 | 320 | 1,000 | 100 | 3,920 |",
            text,
        )
        self.assertIn(
            "| reviewer page:home | claude | claude-sonnet | 1 | 1 | 0 | 0 | 3.00s | 400 | 50 | 0 | 0 | 450 |",
            text,
        )
        self.assertIn(
            "| unit:about/header | antigravity | gemini-flash | 1 | 1 | 0 | 0 | 1.00s | 200 | 50 | 0 | 0 | 250 |",
            text,
        )
        self.assertIn(
            "| verifier page:home | opencode | deepseek-v4.1 | 2 | 1 | 1 | 0 | 1.50s | 120 (+1 unknown) | 40 | 0 | 0 | 150 (+1 unknown) |",
            text,
        )
        self.assertIn(
            "| **total** | | | 8 | 6 | 2 | 0 | 23.50s | 4,520 (+1 unknown) | 660 | 1,200 | 150 | 6,520 (+1 unknown) |",
            text,
        )
        self.assertIn("`run-beta` has no `ledger.jsonl`", text)
        self.assertIn("1 malformed ledger line(s) skipped.", text)
        self.assertIn("Ledger records with unknown fields: model=1, tokens=1.", text)

    def test_report_never_reads_or_prints_prompt_content(self) -> None:
        result = self.run_cli("--project", str(FIXTURE_PROJECT))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("TOPSECRET_PROMPT_SHOULD_NOT_APPEAR", result.stdout)
        self.assertNotIn("TOPSECRET_REQUEST_SHOULD_NOT_APPEAR", result.stdout)
        self.assertNotIn("TOPSECRET", result.stdout)

    def test_run_filter_limits_to_requested_run(self) -> None:
        result = self.run_cli("--project", str(FIXTURE_PROJECT), "--run", "run-partial")
        self.assertEqual(result.returncode, 0, result.stderr)
        text = result.stdout
        self.assertIn("Runs: 1 (1 with ledger, 0 without)", text)
        self.assertIn("verifier page:home", text)
        self.assertNotIn("page:home | codex", text)
        self.assertNotIn("run-beta", text)
        self.assertIn("1 malformed ledger line(s) skipped.", text)

    def test_json_output_has_structured_totals_and_nulls_for_unknowns(self) -> None:
        result = self.run_cli("--project", str(FIXTURE_PROJECT), "--json")
        self.assertEqual(result.returncode, 0, result.stderr)
        data = json.loads(result.stdout)
        self.assertEqual(data["schema_version"], 1)
        self.assertEqual([run["id"] for run in data["runs"]], ["run-alpha", "run-beta", "run-partial"])
        self.assertEqual(data["unknowns"]["missing_ledger_runs"], ["run-beta"])
        self.assertEqual(data["unknowns"]["malformed_lines"], 1)
        self.assertEqual(data["unknowns"]["fields"], {"model": 1, "outcome": 0, "timing": 0, "tokens": 1})
        self.assertEqual(data["totals"]["calls"], 8)
        self.assertEqual(data["totals"]["completed"], 6)
        self.assertEqual(data["totals"]["failed"], 2)
        self.assertEqual(data["totals"]["seconds"], {"value": 23.5, "known": 8, "unknown": 0})
        self.assertEqual(data["totals"]["total_tokens"], {"value": 6520.0, "known": 7, "unknown": 1})

        unknown_model = next(row for row in data["rows"] if row["agent"] == "page:about")
        self.assertIsNone(unknown_model["model"])
        self.assertEqual(unknown_model["total_tokens"]["value"], 400.0)

    def test_runs_dir_and_custom_fixture_with_missing_timing_and_outcome(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "runs"
            run = root / "r1"
            run.mkdir(parents=True)
            (run / "ledger.jsonl").write_text(
                json.dumps(
                    {
                        "role": "worker",
                        "page": "x",
                        "harness": "h",
                        "model": "m",
                        "seconds": None,
                        "ok": "yes",
                        "input": 10,
                        "output": 5,
                    }
                )
                + "\n",
                encoding="utf-8",
            )
            data = report_module.build_report(runs_dir=str(root))
            self.assertEqual(data["rows"][0]["outcome_unknown"], 1)
            self.assertEqual(data["rows"][0]["seconds"]["unknown"], 1)
            self.assertEqual(data["rows"][0]["seconds"]["value"], None)
            self.assertEqual(data["unknowns"]["fields"]["outcome"], 1)
            self.assertEqual(data["unknowns"]["fields"]["timing"], 1)
            md = report_module.render_markdown(data)
            self.assertIn("| page:x | h | m | 1 | 0 | 0 | 1 | unknown | 10 | 5 | 0 | 0 | 15 |", md)

    def test_missing_runs_directory_and_unknown_run_are_setup_errors(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            missing = self.run_cli("--project", str(tmp))
            self.assertEqual(missing.returncode, 2)
            self.assertIn("runs directory not found", missing.stderr)

        missing_run = self.run_cli("--project", str(FIXTURE_PROJECT), "--run", "does-not-exist")
        self.assertEqual(missing_run.returncode, 2)
        self.assertIn("run not found", missing_run.stderr)

        traversal = self.run_cli("--project", str(FIXTURE_PROJECT), "--run", "../run-alpha")
        self.assertEqual(traversal.returncode, 2)
        self.assertIn("invalid run id", traversal.stderr)

    def test_source_has_no_network_or_telemetry_imports(self) -> None:
        source = REPORT.read_text(encoding="utf-8")
        lowered = source.lower()
        for forbidden in ("import urllib", "import requests", "import socket", "import http", "from urllib", "telemetry_url", "fetch("):
            self.assertNotIn(forbidden, lowered)


if __name__ == "__main__":
    unittest.main()

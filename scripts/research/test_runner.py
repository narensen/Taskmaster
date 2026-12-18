#!/usr/bin/env python3
"""Offline tests for scripts/research/runner.py."""

from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

RUNNER = Path(__file__).with_name("runner.py")


class RunnerTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.tmp = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def run_cli(
        self,
        args: list[str],
        cwd: Path | None = None,
        env: dict[str, str] | None = None,
    ) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, str(RUNNER), *args],
            cwd=str(cwd or self.tmp),
            env=env,
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )

    def test_repeats_capture_outputs_datasets_durations_and_report(self) -> None:
        workdir = self.tmp / "work"
        workdir.mkdir()
        dataset = workdir / "data.txt"
        dataset.write_bytes(b"dataset contents\n")
        expected_hash = hashlib.sha256(dataset.read_bytes()).hexdigest()
        out = self.tmp / "run"

        code = (
            "import sys; print('hello-out'); "
            "print('hello-err', file=sys.stderr)"
        )
        result = self.run_cli(
            [
                "run",
                "--name",
                "demo",
                "--out",
                str(out),
                "--repeat",
                "2",
                "--timeout",
                "5",
                "--dataset",
                "data.txt",
                "--cwd",
                str(workdir),
                "--",
                sys.executable,
                "-c",
                code,
            ]
        )
        self.assertEqual(result.returncode, 0, result.stderr)

        manifest = json.loads((out / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["schema_version"], 1)
        self.assertEqual(manifest["name"], "demo")
        self.assertEqual(manifest["command"]["argv"][-1], code)
        self.assertEqual(manifest["command"]["repeat"], 2)
        self.assertEqual(manifest["command"]["timeout_seconds"], 5.0)
        self.assertEqual(manifest["datasets"], [
            {
                "path": "data.txt",
                "bytes": len(b"dataset contents\n"),
                "sha256": expected_hash,
            }
        ])
        self.assertFalse(manifest["environment"]["recorded"])
        self.assertEqual(len(manifest["repeats"]), 2)

        for index, repeat in enumerate(manifest["repeats"], start=1):
            self.assertEqual(repeat["index"], index)
            self.assertEqual(repeat["status"], "ok")
            self.assertEqual(repeat["exit_code"], 0)
            self.assertFalse(repeat["timed_out"])
            self.assertGreaterEqual(repeat["duration_ms"], 0.0)
            stdout_path = out / repeat["stdout_file"]
            stderr_path = out / repeat["stderr_file"]
            self.assertEqual(stdout_path.read_text(encoding="utf-8"), "hello-out\n")
            self.assertEqual(stderr_path.read_text(encoding="utf-8"), "hello-err\n")
            self.assertEqual(repeat["stdout_bytes"], len(b"hello-out\n"))
            self.assertEqual(repeat["stderr_bytes"], len(b"hello-err\n"))
            self.assertNotEqual(repeat["stdout_file"], repeat["stderr_file"])

        summary = manifest["summary"]
        self.assertEqual(summary["repeats"], 2)
        self.assertEqual(summary["succeeded"], 2)
        self.assertEqual(summary["failed"], 0)
        self.assertEqual(summary["successful_duration_ms"]["count"], 2)

        report = (out / "report.md").read_text(encoding="utf-8")
        self.assertIn("# Experiment report: demo", report)
        self.assertIn(expected_hash, report)
        self.assertIn("hello-out", report)
        self.assertIn("repeat-01.stdout.txt", report)
        self.assertIn("repeat-01.stderr.txt", report)
        self.assertIn("| Succeeded | 2 |", report)

    def test_run_help_without_command(self) -> None:
        result = self.run_cli(["run", "--help"])
        self.assertEqual(result.returncode, 0)
        self.assertIn("--timeout", result.stdout)

    def test_invalid_timeouts_do_not_launch(self) -> None:
        for value in ("nan", "inf", "0"):
            result = self.run_cli(["run", "--timeout", value, "--", sys.executable, "-V"])
            self.assertEqual(result.returncode, 2)
        self.assertFalse((self.tmp / "experiments").exists())

    def test_timeout_kills_command_and_marks_timeout(self) -> None:
        out = self.tmp / "timeout-run"
        started = time.monotonic()
        result = self.run_cli(
            [
                "run",
                "--out",
                str(out),
                "--timeout",
                "0.2",
                "--cwd",
                str(self.tmp),
                "--",
                sys.executable,
                "-c",
                "import time; time.sleep(10)",
            ]
        )
        elapsed = time.monotonic() - started
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertLess(elapsed, 5.0)

        manifest = json.loads((out / "manifest.json").read_text(encoding="utf-8"))
        repeat = manifest["repeats"][0]
        self.assertEqual(repeat["status"], "timeout")
        self.assertTrue(repeat["timed_out"])
        self.assertNotEqual(repeat["exit_code"], 0)
        self.assertEqual(manifest["summary"]["timed_out"], 1)
        self.assertEqual(manifest["summary"]["succeeded"], 0)

    def test_nonzero_exit_is_failed_and_returns_nonzero(self) -> None:
        out = self.tmp / "failed-run"
        result = self.run_cli(
            [
                "run",
                "--out",
                str(out),
                "--cwd",
                str(self.tmp),
                "--",
                sys.executable,
                "-c",
                "import sys; print('oops', file=sys.stderr); sys.exit(3)",
            ]
        )
        self.assertEqual(result.returncode, 1, result.stderr)
        manifest = json.loads((out / "manifest.json").read_text(encoding="utf-8"))
        repeat = manifest["repeats"][0]
        self.assertEqual(repeat["status"], "failed")
        self.assertEqual(repeat["exit_code"], 3)
        self.assertEqual((out / repeat["stderr_file"]).read_text(), "oops\n")
        self.assertEqual(manifest["summary"]["failed"], 1)

    def test_launch_error_is_recorded_without_crash(self) -> None:
        out = self.tmp / "error-run"
        result = self.run_cli(
            [
                "run",
                "--out",
                str(out),
                "--cwd",
                str(self.tmp),
                "--",
                str(self.tmp / "definitely-missing-command"),
            ]
        )
        self.assertEqual(result.returncode, 1, result.stderr)
        manifest = json.loads((out / "manifest.json").read_text(encoding="utf-8"))
        repeat = manifest["repeats"][0]
        self.assertEqual(repeat["status"], "error")
        self.assertIsNone(repeat["exit_code"])
        self.assertIn("error", repeat)
        self.assertEqual(manifest["summary"]["errors"], 1)
        self.assertIn("failed to start command", (out / repeat["stderr_file"]).read_text())

    def test_environment_secrets_are_not_recorded(self) -> None:
        secret = "super-secret-research-token-value"
        env = os.environ.copy()
        env["TM_RESEARCH_TEST_SECRET"] = secret
        out = self.tmp / "secret-run"
        result = self.run_cli(
            [
                "run",
                "--out",
                str(out),
                "--cwd",
                str(self.tmp),
                "--",
                sys.executable,
                "-c",
                "print('child ran')",
            ],
            env=env,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        manifest_text = (out / "manifest.json").read_text(encoding="utf-8")
        report_text = (out / "report.md").read_text(encoding="utf-8")
        self.assertNotIn(secret, manifest_text)
        self.assertNotIn(secret, report_text)
        self.assertNotIn("TM_RESEARCH_TEST_SECRET", manifest_text)
        self.assertNotIn("TM_RESEARCH_TEST_SECRET", report_text)
        manifest = json.loads(manifest_text)
        self.assertEqual(manifest["environment"], {
            "recorded": False,
            "note": manifest["environment"]["note"],
        })

    @unittest.skipUnless(shutil.which("git"), "git is not installed")
    def test_git_commit_and_dirty_status(self) -> None:
        repo = self.tmp / "repo"
        repo.mkdir()
        git_env = os.environ.copy()
        git_env.update(
            {
                "GIT_AUTHOR_NAME": "Test",
                "GIT_AUTHOR_EMAIL": "test@example.com",
                "GIT_COMMITTER_NAME": "Test",
                "GIT_COMMITTER_EMAIL": "test@example.com",
            }
        )
        subprocess.run(["git", "init", "-q"], cwd=repo, env=git_env, check=True)
        (repo / "tracked.txt").write_text("version 1\n", encoding="utf-8")
        subprocess.run(["git", "add", "tracked.txt"], cwd=repo, env=git_env, check=True)
        subprocess.run(
            ["git", "commit", "-q", "--no-gpg-sign", "-m", "initial"],
            cwd=repo,
            env=git_env,
            check=True,
        )
        expected_commit = subprocess.run(
            ["git", "rev-parse", "HEAD"],
            cwd=repo,
            env=git_env,
            capture_output=True,
            text=True,
            check=True,
        ).stdout.strip()

        clean_out = self.tmp / "clean-run"
        result = self.run_cli(
            [
                "run",
                "--out",
                str(clean_out),
                "--cwd",
                str(repo),
                "--",
                sys.executable,
                "-c",
                "print('clean')",
            ]
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        clean_manifest = json.loads((clean_out / "manifest.json").read_text())
        self.assertTrue(clean_manifest["git"]["available"])
        self.assertEqual(clean_manifest["git"]["commit"], expected_commit)
        self.assertFalse(clean_manifest["git"]["dirty"])
        self.assertEqual(clean_manifest["git"]["status_porcelain"], [])

        (repo / "tracked.txt").write_text("version 2\n", encoding="utf-8")
        (repo / "untracked.txt").write_text("new\n", encoding="utf-8")
        dirty_out = self.tmp / "dirty-run"
        result = self.run_cli(
            [
                "run",
                "--out",
                str(dirty_out),
                "--cwd",
                str(repo),
                "--",
                sys.executable,
                "-c",
                "print('dirty')",
            ]
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        dirty_manifest = json.loads((dirty_out / "manifest.json").read_text())
        self.assertTrue(dirty_manifest["git"]["dirty"])
        self.assertIn(" M tracked.txt", dirty_manifest["git"]["status_porcelain"])
        self.assertIn("?? untracked.txt", dirty_manifest["git"]["status_porcelain"])
        report = (dirty_out / "report.md").read_text()
        self.assertIn("| Dirty | yes |", report)
        self.assertIn("?? untracked.txt", report)

    def test_missing_dataset_fails_before_running(self) -> None:
        out = self.tmp / "missing-dataset"
        result = self.run_cli(
            [
                "run",
                "--out",
                str(out),
                "--dataset",
                "does-not-exist.txt",
                "--cwd",
                str(self.tmp),
                "--",
                sys.executable,
                "-c",
                "print('should not run')",
            ]
        )
        self.assertEqual(result.returncode, 2)
        self.assertIn("dataset not found", result.stderr)
        self.assertFalse(out.exists())

    def test_nonempty_output_directory_is_rejected(self) -> None:
        out = self.tmp / "occupied"
        out.mkdir()
        (out / "existing.txt").write_text("keep me", encoding="utf-8")
        result = self.run_cli(
            [
                "run",
                "--out",
                str(out),
                "--cwd",
                str(self.tmp),
                "--",
                sys.executable,
                "-c",
                "print('nope')",
            ]
        )
        self.assertEqual(result.returncode, 2)
        self.assertIn("not empty", result.stderr)
        self.assertEqual((out / "existing.txt").read_text(), "keep me")

    def test_compare_manifests_writes_markdown(self) -> None:
        dataset = self.tmp / "data.bin"
        dataset.write_bytes(b"abc")
        manifests = []
        for name, sleep_code in (("alpha", "pass"), ("beta", "import time; time.sleep(0.01)")):
            out = self.tmp / f"run-{name}"
            result = self.run_cli(
                [
                    "run",
                    "--name",
                    name,
                    "--out",
                    str(out),
                    "--dataset",
                    "data.bin",
                    "--cwd",
                    str(self.tmp),
                    "--",
                    sys.executable,
                    "-c",
                    sleep_code,
                ]
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            manifests.append(out / "manifest.json")

        comparison_path = self.tmp / "comparison.md"
        result = self.run_cli(
            ["compare", "--out", str(comparison_path), *map(str, manifests)]
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        comparison = comparison_path.read_text(encoding="utf-8")
        self.assertIn("# Experiment comparison", comparison)
        self.assertIn("alpha", comparison)
        self.assertIn("beta", comparison)
        self.assertIn(hashlib.sha256(b"abc").hexdigest(), comparison)
        self.assertNotIn("Dataset hash differences", comparison)

    def test_compare_detects_dataset_hash_mismatch(self) -> None:
        manifests = []
        for name, content in (("one", b"first"), ("two", b"second")):
            dataset = self.tmp / f"{name}.txt"
            dataset.write_bytes(content)
            out = self.tmp / f"run-{name}"
            result = self.run_cli(
                [
                    "run",
                    "--name",
                    name,
                    "--out",
                    str(out),
                    "--dataset",
                    f"{name}.txt",
                    "--cwd",
                    str(self.tmp),
                    "--",
                    sys.executable,
                    "-c",
                    "pass",
                ]
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            manifests.append(out / "manifest.json")
        # Both manifests must reference the same dataset path to trigger the warning.
        first_path = manifests[0]
        second_path = manifests[1]
        first = json.loads(first_path.read_text())
        second = json.loads(second_path.read_text())
        first["datasets"][0]["path"] = "shared.txt"
        second["datasets"][0]["path"] = "shared.txt"
        first_path.write_text(json.dumps(first) + "\n")
        second_path.write_text(json.dumps(second) + "\n")

        result = self.run_cli(["compare", str(first_path), str(second_path)])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Dataset hash differences", result.stdout)
        self.assertIn("shared.txt", result.stdout)


if __name__ == "__main__":
    unittest.main()

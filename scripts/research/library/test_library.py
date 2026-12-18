#!/usr/bin/env python3
"""Offline, fixture-based tests for scripts/research/library/library.py."""

from __future__ import annotations

import contextlib
import dataclasses
import io
import os
import sqlite3
import stat
import subprocess
import sys
import tempfile
import unittest
import urllib.error
import urllib.parse
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import library  # noqa: E402

FIXTURE = HERE / "fixtures" / "arxiv_feed.xml"
LIBRARY_SCRIPT = HERE / "library.py"


class FakeResponse:
    def __init__(self, body: bytes) -> None:
        self.body = body

    def __enter__(self) -> "FakeResponse":
        return self

    def __exit__(self, exc_type, exc, tb) -> bool:
        return False

    def read(self, size: int = -1) -> bytes:
        if size is None or size < 0:
            return self.body
        return self.body[:size]


class FakeArxiv:
    def __init__(self, body: bytes | None = None) -> None:
        self.body = FIXTURE.read_bytes() if body is None else body
        self.calls: list[tuple[str, float | None]] = []

    def __call__(self, request, timeout=None):
        self.calls.append((request.full_url, timeout))
        return FakeResponse(self.body)

    def params(self, index: int = 0) -> dict[str, list[str]]:
        query = urllib.parse.urlsplit(self.calls[index][0]).query
        return urllib.parse.parse_qs(query)


class LibraryTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.tmp = Path(self._tmp.name)
        self.db = self.tmp / "private" / "library.sqlite3"

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def run_main(self, args: list[str]) -> tuple[int, str, str]:
        stdout = io.StringIO()
        stderr = io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            code = library.main(args)
        return code, stdout.getvalue(), stderr.getvalue()

    def save_fixture(self, db: Path | None = None) -> tuple[int, str, str]:
        fake = FakeArxiv()
        with mock.patch.object(library.urllib.request, "urlopen", fake):
            code, out, err = self.run_main(
                [
                    "save",
                    "--online",
                    "--db",
                    str(db or self.db),
                    "1706.03762",
                    "hep-th/9901001",
                ]
            )
        self.assertEqual(code, 0, err)
        return code, out, err

    def db_rows(self, db: Path | None = None) -> list[sqlite3.Row]:
        conn = sqlite3.connect(db or self.db)
        conn.row_factory = sqlite3.Row
        try:
            return conn.execute(
                "SELECT * FROM papers ORDER BY arxiv_id"
            ).fetchall()
        finally:
            conn.close()

    def test_parse_fixture_extracts_metadata_without_network(self) -> None:
        with mock.patch.object(
            library.urllib.request, "urlopen", side_effect=AssertionError("network")
        ):
            papers = library.parse_arxiv_feed(FIXTURE.read_bytes())

        self.assertEqual([paper.arxiv_id for paper in papers], ["1706.03762", "hep-th/9901001"])
        attention, old = papers
        self.assertEqual(attention.version, "v5")
        self.assertEqual(attention.title, "Attention Is All You Need")
        self.assertEqual(
            attention.summary,
            "The dominant sequence transduction models are based on complex recurrent "
            "or convolutional neural networks. We propose a new simple network "
            "architecture, the Transformer.",
        )
        self.assertEqual(attention.authors[0], "Ashish Vaswani")
        self.assertIn("Łukasz Kaiser", attention.authors)
        self.assertEqual(attention.published, "2017-06-12T17:57:34Z")
        self.assertEqual(attention.primary_category, "cs.CL")
        self.assertEqual(attention.categories, ("cs.CL", "cs.LG"))
        self.assertEqual(attention.doi, "10.48550/arXiv.1706.03762")
        self.assertEqual(attention.journal_ref, "NeurIPS 2017")
        self.assertEqual(attention.comment, "15 pages, 5 figures")
        self.assertEqual(attention.abs_url, "https://arxiv.org/abs/1706.03762")
        self.assertNotIn("/pdf/", attention.abs_url)

        self.assertEqual(old.version, "v2")
        self.assertEqual(old.title, "Old Style Identifier & Duality")
        self.assertEqual(old.authors, ("Jane Doe", "John Roe"))
        self.assertIsNone(old.doi)
        self.assertEqual(old.abs_url, "https://arxiv.org/abs/hep-th/9901001")

    def test_normalize_arxiv_id(self) -> None:
        cases = {
            "1706.03762": "1706.03762",
            "arXiv:1706.03762v5": "1706.03762",
            "https://arxiv.org/abs/1706.03762v5": "1706.03762",
            "http://www.arxiv.org/pdf/1706.03762v5.pdf": "1706.03762",
            "  ARXIV:hep-th/9901001v2  ": "hep-th/9901001",
            "https://arxiv.org/abs/math.GT/0309136": "math.gt/0309136",
        }
        for raw, expected in cases.items():
            with self.subTest(raw=raw):
                self.assertEqual(library.normalize_arxiv_id(raw), expected)

        for invalid in ("", "not-an-id", "https://example.com/abs/1706.03762", "1234.5"):
            with self.subTest(invalid=invalid):
                with self.assertRaises(ValueError):
                    library.normalize_arxiv_id(invalid)

    def test_parse_feed_errors_and_empty_feed(self) -> None:
        with self.assertRaisesRegex(library.LibraryError, "invalid arXiv Atom response"):
            library.parse_arxiv_feed(b"not xml")
        error_feed = b"""
        <feed xmlns="http://www.w3.org/2005/Atom">
          <entry>
            <id>http://arxiv.org/api/errors#incorrect_id_format_for_nope</id>
            <title>Error</title>
            <summary>incorrect id format for nope</summary>
          </entry>
        </feed>
        """
        with self.assertRaisesRegex(library.LibraryError, "incorrect id format"):
            library.parse_arxiv_feed(error_feed)
        empty_feed = b'<feed xmlns="http://www.w3.org/2005/Atom"></feed>'
        self.assertEqual(library.parse_arxiv_feed(empty_feed), [])

    def test_online_search_is_opt_in_uses_timeout_and_does_not_save(self) -> None:
        fake = FakeArxiv()
        with mock.patch.object(library.urllib.request, "urlopen", fake):
            code, out, err = self.run_main(
                [
                    "search",
                    "--online",
                    "--limit",
                    "2",
                    "--timeout",
                    "5",
                    "attention",
                    "transformer",
                ]
            )
        self.assertEqual(code, 0, err)
        self.assertEqual(len(fake.calls), 1)
        url, timeout = fake.calls[0]
        self.assertTrue(url.startswith("https://export.arxiv.org/api/query?"))
        self.assertNotIn("/pdf/", url)
        self.assertEqual(timeout, 5.0)
        params = fake.params()
        self.assertEqual(params["search_query"], ['all:"attention transformer"'])
        self.assertEqual(params["max_results"], ["2"])
        self.assertEqual(params["start"], ["0"])
        self.assertIn("1. Attention Is All You Need", out)
        self.assertIn("Abstract:", out)
        self.assertIn("Nothing was saved", out)
        self.assertFalse(self.db.exists())

    def test_online_search_raw_query_and_default_limit(self) -> None:
        fake = FakeArxiv()
        with mock.patch.object(library.urllib.request, "urlopen", fake):
            code, out, err = self.run_main(
                [
                    "search",
                    "--online",
                    "--raw-query",
                    "au:Vaswani AND ti:attention",
                ]
            )
        self.assertEqual(code, 0, err)
        self.assertEqual(fake.params()["search_query"], ["au:Vaswani AND ti:attention"])
        self.assertEqual(fake.params()["max_results"], ["10"])

    def test_online_search_validates_limit_and_raw_query_without_network(self) -> None:
        with mock.patch.object(
            library.urllib.request, "urlopen", side_effect=AssertionError("network")
        ):
            code, _, err = self.run_main(
                ["search", "--online", "--limit", "101", "attention"]
            )
            self.assertEqual(code, 2)
            self.assertIn("between 1 and 100", err)

            code, _, err = self.run_main(
                ["search", "--raw-query", "attention"]
            )
            self.assertEqual(code, 2)
            self.assertIn("requires --online", err)

    def test_network_failures_are_clean_and_respect_timeout(self) -> None:
        timeout_error = urllib.error.URLError(TimeoutError("timed out"))
        with mock.patch.object(
            library.urllib.request, "urlopen", side_effect=timeout_error
        ):
            code, _, err = self.run_main(
                ["search", "--online", "--timeout", "0.5", "attention"]
            )
        self.assertEqual(code, 1)
        self.assertIn("timed out after 0.5s", err)
        self.assertNotIn("Traceback", err)
        self.assertFalse(self.db.exists())

        http_error = urllib.error.HTTPError(
            "https://export.arxiv.org/api/query", 503, "unavailable", {}, None
        )
        with mock.patch.object(library.urllib.request, "urlopen", side_effect=http_error):
            code, _, err = self.run_main(["search", "--online", "attention"])
        self.assertEqual(code, 1)
        self.assertIn("HTTP 503", err)

        for bad_timeout in ("0", "-1", "nan", "inf"):
            with self.subTest(timeout=bad_timeout):
                with self.assertRaises(SystemExit) as raised:
                    self.run_main(
                        ["search", "--online", "--timeout", bad_timeout, "attention"]
                    )
                self.assertEqual(raised.exception.code, 2)

    def test_save_requires_online_and_valid_ids_without_network(self) -> None:
        with mock.patch.object(
            library.urllib.request, "urlopen", side_effect=AssertionError("network")
        ):
            code, _, err = self.run_main(
                ["save", "--db", str(self.db), "1706.03762"]
            )
            self.assertEqual(code, 2)
            self.assertIn("--online", err)
            self.assertFalse(self.db.exists())

            code, _, err = self.run_main(
                ["save", "--online", "--db", str(self.db), "not-an-id"]
            )
            self.assertEqual(code, 2)
            self.assertIn("invalid arXiv ID", err)
            self.assertFalse(self.db.exists())

    def test_save_deduplicates_versions_and_updates_existing_rows(self) -> None:
        fake = FakeArxiv()
        with mock.patch.object(library.urllib.request, "urlopen", fake):
            code, out, err = self.run_main(
                [
                    "save",
                    "--online",
                    "--timeout",
                    "3",
                    "--db",
                    str(self.db),
                    "arXiv:1706.03762v5",
                    "https://arxiv.org/abs/1706.03762v4",
                    "hep-th/9901001",
                ]
            )
        self.assertEqual(code, 0, err)
        self.assertEqual(len(fake.calls), 1)
        self.assertEqual(fake.calls[0][1], 3.0)
        self.assertEqual(
            fake.params()["id_list"], ["1706.03762,hep-th/9901001"]
        )
        self.assertNotIn("/pdf/", fake.calls[0][0])
        self.assertIn("Saved 2 new, 0 updated (2 selected).", out)
        rows = self.db_rows()
        self.assertEqual(len(rows), 2)
        self.assertEqual(stat.S_IMODE(self.db.stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(self.db.parent.stat().st_mode), 0o700)

        # Re-saving a version updates the existing canonical ID instead of adding a row.
        fake = FakeArxiv()
        with mock.patch.object(library.urllib.request, "urlopen", fake):
            code, out, err = self.run_main(
                [
                    "save",
                    "--online",
                    "--db",
                    str(self.db),
                    "1706.03762v1",
                ]
            )
        self.assertEqual(code, 0, err)
        self.assertEqual(fake.params()["id_list"], ["1706.03762"])
        self.assertIn("Saved 0 new, 1 updated (1 selected).", out)
        rows = self.db_rows()
        self.assertEqual(len(rows), 2)
        attention = next(row for row in rows if row["arxiv_id"] == "1706.03762")
        self.assertEqual(attention["version"], "v5")

    def test_save_deduplicates_duplicate_entries_in_one_feed(self) -> None:
        papers = library.parse_arxiv_feed(FIXTURE.read_bytes())
        duplicate = dataclasses.replace(papers[0], title="Attention Is All You Need (updated)")
        conn = library.open_library(self.db)
        try:
            new, updated = library.save_papers(conn, [papers[0], duplicate, papers[1]])
        finally:
            conn.close()
        self.assertEqual(len(new), 2)
        self.assertEqual(len(updated), 0)
        self.assertEqual(len(self.db_rows()), 2)
        attention = next(
            row for row in self.db_rows() if row["arxiv_id"] == "1706.03762"
        )
        self.assertEqual(attention["title"], "Attention Is All You Need (updated)")

    def test_save_missing_feed_entry_is_an_error_and_writes_nothing(self) -> None:
        only_old = b"""
        <feed xmlns="http://www.w3.org/2005/Atom">
          <entry>
            <id>http://arxiv.org/abs/hep-th/9901001v2</id>
            <title>Old Style Identifier</title>
            <summary>Only one entry in this fixture.</summary>
          </entry>
        </feed>
        """
        fake = FakeArxiv(only_old)
        with mock.patch.object(library.urllib.request, "urlopen", fake):
            code, _, err = self.run_main(
                ["save", "--online", "--db", str(self.db), "1706.03762"]
            )
        self.assertEqual(code, 1)
        self.assertIn("no metadata for: 1706.03762", err)
        self.assertFalse(self.db.exists())

    def test_offline_search_and_list_never_call_network(self) -> None:
        self.save_fixture()
        with mock.patch.object(
            library.urllib.request, "urlopen", side_effect=AssertionError("network")
        ):
            code, out, err = self.run_main(
                ["search", "--db", str(self.db), "transformer"]
            )
            self.assertEqual(code, 0, err)
            self.assertIn("Attention Is All You Need", out)
            self.assertNotIn("Old Style Identifier", out)

            code, out, err = self.run_main(
                ["search", "--db", str(self.db), "Jane Doe"]
            )
            self.assertEqual(code, 0, err)
            self.assertIn("Old Style Identifier", out)
            self.assertNotIn("Attention Is All You Need", out)

            code, out, err = self.run_main(
                ["search", "--db", str(self.db), "%"]
            )
            self.assertEqual(code, 0, err)
            self.assertIn("No saved papers matched", out)

            code, out, err = self.run_main(
                ["list", "--db", str(self.db), "--limit", "1"]
            )
            self.assertEqual(code, 0, err)
            self.assertIn("1. Attention Is All You Need", out)
            self.assertNotIn("Old Style Identifier", out)

    def test_export_markdown_and_filters(self) -> None:
        self.save_fixture()
        with mock.patch.object(
            library.urllib.request, "urlopen", side_effect=AssertionError("network")
        ):
            code, out, err = self.run_main(["export", "--db", str(self.db)])
        self.assertEqual(code, 0, err)
        self.assertTrue(out.startswith("# Citations\n\n"))
        self.assertIn("Ashish Vaswani", out)
        self.assertIn("(2017). *Attention Is All You Need*.", out)
        self.assertIn("arXiv:1706.03762.", out)
        self.assertIn("<https://arxiv.org/abs/1706.03762>.", out)
        self.assertIn("DOI: <https://doi.org/10.48550/arXiv.1706.03762>.", out)
        self.assertIn("*NeurIPS 2017*.", out)
        self.assertIn("Old Style Identifier & Duality", out)
        self.assertLess(out.index("Attention Is All You Need"), out.index("Old Style Identifier"))

        code, out, err = self.run_main(
            ["export", "--db", str(self.db), "--query", "Duality"]
        )
        self.assertEqual(code, 0, err)
        self.assertIn("Old Style Identifier", out)
        self.assertNotIn("Attention Is All You Need", out)

        code, out, err = self.run_main(
            [
                "export",
                "--db",
                str(self.db),
                "--id",
                "arXiv:1706.03762v2",
                "--id",
                "hep-th/9901001",
            ]
        )
        self.assertEqual(code, 0, err)
        self.assertIn("Attention Is All You Need", out)
        self.assertIn("Old Style Identifier", out)

        out_path = self.tmp / "citations.md"
        code, out, err = self.run_main(
            ["export", "--db", str(self.db), "--out", str(out_path)]
        )
        self.assertEqual(code, 0, err)
        self.assertIn(f"Citations: {out_path}", out)
        self.assertTrue(out_path.read_text(encoding="utf-8").startswith("# Citations"))

        code, _, err = self.run_main(
            ["export", "--db", str(self.db), "--id", "9999.99999"]
        )
        self.assertEqual(code, 2)
        self.assertIn("not in library", err)

    def test_export_preserves_database_and_existing_files(self) -> None:
        self.assertEqual(self.save_fixture()[0], 0)
        output = self.tmp / "citations.md"
        args = ["export", "--db", str(self.db), "--out"]
        self.assertEqual(self.run_main([*args, str(output)])[0], 0)
        self.assertEqual(output.stat().st_mode & 0o777, 0o600)
        output.write_text("my notes", encoding="utf-8")
        link = self.tmp / "link"
        link.symlink_to(output)
        for path in (output, link, self.db):
            code, _, err = self.run_main([*args, str(path)])
            self.assertEqual(code, 1)
            self.assertIn("refusing to overwrite", err)
        self.assertEqual(output.read_text(encoding="utf-8"), "my notes")
        self.assertEqual(self.run_main(["list", "--db", str(self.db)])[0], 0)

    def test_export_escapes_markdown_metadata_and_handles_empty_library(self) -> None:
        conn = library.open_library(self.db)
        try:
            paper = dataclasses.replace(
                library.parse_arxiv_feed(FIXTURE.read_bytes())[0],
                title="A *Tricky* _Title_",
                authors=("A_B", "C*D"),
            )
            library.save_papers(conn, [paper])
        finally:
            conn.close()
        code, out, err = self.run_main(["export", "--db", str(self.db)])
        self.assertEqual(code, 0, err)
        self.assertIn(r"A \*Tricky\* \_Title\_", out)
        self.assertIn(r"A\_B, C\*D", out)

        empty_db = self.tmp / "empty.sqlite3"
        code, out, err = self.run_main(["export", "--db", str(empty_db)])
        self.assertEqual(code, 0, err)
        self.assertIn("# Citations", out)
        self.assertIn("No saved papers.", out)

    def test_default_db_path_uses_xdg_data_home(self) -> None:
        data_home = self.tmp / "data"
        with mock.patch.dict(
            os.environ, {"XDG_DATA_HOME": str(data_home)}, clear=False
        ):
            self.assertEqual(
                library.default_db_path(),
                data_home / "taskmaster" / "research-library.sqlite3",
            )

    def test_cli_subprocess_offline_and_help(self) -> None:
        self.save_fixture()
        env = os.environ.copy()
        env["http_proxy"] = "http://127.0.0.1:1"
        env["https_proxy"] = "http://127.0.0.1:1"
        result = subprocess.run(
            [
                sys.executable,
                str(LIBRARY_SCRIPT),
                "search",
                "--db",
                str(self.db),
                "transformer",
            ],
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
            env=env,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Attention Is All You Need", result.stdout)

        result = subprocess.run(
            [sys.executable, str(LIBRARY_SCRIPT), "--help"],
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("search", result.stdout)
        self.assertIn("--online", result.stdout)


if __name__ == "__main__":
    unittest.main()

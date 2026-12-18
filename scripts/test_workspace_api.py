"""Exercise the daemon's embedded tool protocol without live services."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent


class WorkspaceTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)

    def run_tool(self, tool, request, setup="", *, error=None):
        path = {"research": "research/library/library.py", "handoff": "handoff/handoff.py",
                "swarm": "swarm/report.py"}[tool]
        code = (ROOT / path).read_text().split("if __name__ ==")[0]
        code += "\n" + setup + "\n" + (ROOT / "workspace_api.py").read_text()
        result = subprocess.run(
            [sys.executable, "-I", "-c", code, tool, str(self.home)],
            env={"HOME": str(self.home), "PATH": os.environ["PATH"]},
            input=json.dumps(request), capture_output=True, text=True, timeout=10,
        )
        if error:
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(error, result.stderr)
            return
        self.assertEqual(result.returncode, 0, result.stderr)
        return json.loads(result.stdout)

    def test_research_round_trip(self):
        self.assertEqual(self.run_tool("research", {"action":"list"})["papers"], [])
        feed = ROOT / "research/library/fixtures/arxiv_feed.xml"
        mock = f"fetch_arxiv = lambda *args: parse_arxiv_feed(Path({str(feed)!r}).read_bytes())"
        ids = ["1706.03762"]
        result = self.run_tool("research", {"action":"save","ids":ids,"online":True}, mock)
        self.assertEqual(result["papers"][0]["arxiv_id"], ids[0])
        result = self.run_tool("research", {"action":"search","query":"Attention"})
        self.assertEqual(len(result["papers"]), 1)
        result = self.run_tool("research", {"action":"export","ids":ids})
        self.assertIn(ids[0], result["markdown"])

    def test_target_is_bound_to_project_and_script_stays_private(self):
        config = self.home / ".taskmaster/handoff-targets.json"
        config.parent.mkdir()
        target = dict(name="Lab", host="lab", script="/tools/handoff.py", destination="/work/new")
        config.write_text(json.dumps([dict(target, project=str(self.home)),
                                      dict(target, project="/other", name="Other")]))
        result = self.run_tool("handoff", {"action":"targets"})
        self.assertEqual(result["targets"], [{"name":"Lab","host":"lab","destination":"/work/new"}])

    def test_transfer_checks_root_before_export(self):
        config = self.home / ".taskmaster/handoff-targets.json"
        config.parent.mkdir()
        config.write_text(json.dumps([dict(project=str(self.home), name="Lab", host="lab",
                                           script="/tools/handoff.py", destination="/work/new")]))
        request = {"action": "transfer", "name": "Lab"}
        setup = "transfer_package = lambda *args: None"
        self.run_tool("handoff", request, setup, error="Select the repository root")
        def git(*args):
            return subprocess.check_output(["git", "-C", self.home, *args], text=True).strip()
        git("init", "-q")
        git("add", ".taskmaster")
        git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-qm", "fixture")
        result = self.run_tool("handoff", request, setup)
        self.assertEqual(result, {"commit": git("rev-parse", "HEAD"), "destination": "/work/new"})

    def test_empty_swarm(self):
        self.assertEqual(self.run_tool("swarm", {}), {"runs":[], "rows":[]})


if __name__ == "__main__":
    unittest.main()

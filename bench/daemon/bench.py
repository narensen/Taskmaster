#!/usr/bin/env python3
"""Benchmark Taskmaster daemon read latency, startup, idle CPU, and streaming delay.

Uses only synthetic data in throwaway temp directories and free localhost ports.
Never touches ~/.taskmaster or port 47737, and never calls any paid model.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import gzip
import http.client
import json
import os
import re
import shutil
import signal
import socket
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def percentile(values: list[float], pct: float) -> float:
    if not values:
        return 0.0
    xs = sorted(values)
    idx = min(len(xs) - 1, max(0, int(round((pct / 100.0) * (len(xs) - 1)))))
    return xs[idx]


def proc_stat_snapshot(pid: int) -> tuple[float, float, dict[int, int]]:
    """Return (self_cpu_ms, child_cpu_ms, {tid: voluntary_ctxt_switches})."""
    ticks = os.sysconf("SC_CLK_TCK")
    self_ms = child_ms = 0.0
    try:
        rest = Path(f"/proc/{pid}/stat").read_text(encoding="utf-8").rsplit(")", 1)[1].split()
        self_ms = (int(rest[11]) + int(rest[12])) * 1000.0 / ticks
        child_ms = (int(rest[13]) + int(rest[14])) * 1000.0 / ticks
    except OSError:
        pass
    vol: dict[int, int] = {}
    task_dir = Path(f"/proc/{pid}/task")
    if task_dir.is_dir():
        for tid_path in task_dir.iterdir():
            try:
                tid = int(tid_path.name)
                for line in (tid_path / "status").read_text(encoding="utf-8").splitlines():
                    if line.startswith("voluntary_ctxt_switches:"):
                        vol[tid] = int(line.split(":", 1)[1].strip())
                        break
            except (OSError, ValueError):
                pass
    return self_ms, child_ms, vol


def init_git_repo(path: Path, readme: str) -> None:
    path.mkdir(parents=True, exist_ok=True)
    for cmd in (
        ["git", "init", "-q"],
        ["git", "config", "user.name", "Bench"],
        ["git", "config", "user.email", "bench@example.invalid"],
    ):
        subprocess.run(cmd, cwd=path, check=True)
    (path / "README.md").write_text(readme, encoding="utf-8")
    subprocess.run(["git", "add", "README.md"], cwd=path, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=path, check=True)


def seed_home(home: Path, project: Path, web_dir: Path, sessions_count: int = 300) -> str:
    """Seed synthetic bots, sessions, cards, pages, routines, watch-store, and static assets."""
    tm = home / ".taskmaster"
    tm.mkdir(parents=True, exist_ok=True)
    init_git_repo(project, "# Synthetic Benchmark Project\n")

    now = int(time.time())
    bot_ids = [
        ("taskmaster-pa", "Taskmaster", True, "chad-pa"),
        ("bot-research", "Researcher", False, "custom"),
        ("bot-ops", "Ops Desk", False, "custom"),
        ("bot-writer", "Writer", False, "custom"),
        ("bot-scout", "Feed Scout", False, "custom"),
        ("bot-coder", "Code Helper", False, "custom"),
    ]

    bots = [
        {
            "id": bid,
            "name": name,
            "tagline": f"Synthetic assistant {idx}",
            "description": f"Benchmark bot {name}.",
            "avatar": "/icon.png" if builtin else "nova",
            "model_3d": "chad" if builtin else "lumi",
            "colors": {
                "primary": "#F4F4F6", "secondary": "#18181E", "accent": "#FFFFFF",
                "eyes": "#111116", "bg": "transparent", "finish": "glossy",
            },
            "category": cat, "builtin": builtin, "pinned": idx < 2,
            "harness": "", "model": "", "desktop_mode": "",
            "greeting": f"Hello from {name}.",
            "instructions": f"Assist with synthetic benchmark tasks for {name}.",
            "capabilities": ["computer", "browser", "docs", "memory", "routines", "web", "code", "team"],
            "starters": ["Summarize updates", "Check inbox"],
            "skills": [], "custom_mcps": [], "voice": "", "auto_speak": False,
            "onboarding": {"state": "done", "step": 2, "answers": [], "asked_at": now - 3600},
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": f"2026-01-02T00:00:{idx:02d}Z",
        }
        for idx, (bid, name, builtin, cat) in enumerate(bot_ids)
    ]
    (tm / "bots.json").write_text(json.dumps({"bots": bots}), encoding="utf-8")

    long_para = (
        "Completed synthetic benchmark verification across all planned checkpoints. "
        "Each step validated structured outputs, checked file invariants, and summarized "
        "intermediate observations cleanly without invoking any external service. "
    )
    long_reply = "\n\n".join(f"Section {k}: {long_para * 2}" for k in range(1, 10))
    tools = ("web_search", "browser_read", "file_read", "doc_build")
    sessions = []
    for i in range(sessions_count):
        bid, bname, _, _ = bot_ids[i % len(bot_ids)]
        created = now - (i + 1) * 180
        finished = created + 45
        sessions.append({
            "id": f"comp-{i:04d}",
            "bot_id": bid, "bot_name": bname,
            "bot_avatar": "/icon.png" if bid == "taskmaster-pa" else "nova",
            "task": f"Synthetic benchmark task #{i:04d}: review notes and verify deliverables.",
            "harness": "grok", "model": "grok-4", "status": "done",
            "created_at": created, "finished_at": finished,
            "parent_session_id": f"comp-{i + len(bot_ids):04d}" if i + len(bot_ids) < sessions_count else None,
            "agents": [{
                "id": "main", "name": "Main Agent", "role": "coordinator",
                "task": f"Coordinate synthetic task #{i:04d}",
                "harness": "grok", "model": "grok-4", "status": "done",
                "activity": [f"Completed phase {p}" for p in range(1, 9)],
                "report": long_reply[:800],
            }],
            "steps": [
                {
                    "result_received": True, "seq": s + 1, "ts": created + s,
                    "agent": "main" if s % 4 != 3 else "worker-1",
                    "tool": tools[s % 4],
                    "summary": f"Step {s + 1} for session {i:04d}: inspected synthetic payload #{s + 1}.",
                    "ok": True,
                }
                for s in range(40)
            ],
            "handoff": None,
            "final_reply": f"Reply for session comp-{i:04d}.\n\n{long_reply}",
            "error": None,
            "verification": {
                "verified": True, "action_count": 40, "mutating_actions": 2,
                "typed_or_sent": False, "post_action_screen": False,
                "note": "All 40 synthetic steps succeeded.",
                "checked": [{"text": "Report written.", "state": "confirmed"}],
            },
            "attachments": [], "artifacts": [], "ui_previews": [],
            "stream_text": "", "stream_thought": "", "chain_depth": 0,
            "input_tokens": 12400, "output_tokens": 2100, "cache_read_tokens": 8000,
            "cache_write_tokens": 0, "cost_usd": 0.02, "is_inline": False,
            "job": {
                "status_line": "Done",
                "milestones": [
                    {"seq": 1, "ts": created + 5, "text": "Gathered sources", "kind": "progress"},
                    {"seq": 2, "ts": finished, "text": "Finished summary", "kind": "done"},
                ],
                "asides": [], "steers": [],
            },
            "origin": "user", "notices": [],
        })
    (tm / "computer-history.json").write_text(json.dumps(sessions), encoding="utf-8")

    cards = [
        {
            "id": f"card-{i:04d}", "bot_id": bot_ids[i % len(bot_ids)][0],
            "session_id": f"comp-{i:04d}", "kind": "question" if i % 2 == 0 else "result",
            "created_at": now - i * 60, "status": "open" if i < 20 else "answered",
            "prompt": f"Synthetic card prompt #{i:04d}: confirm preferred summary format.",
            "options": ["Brief", "Detailed", "Bullet points"],
            "multi": False, "allow_custom": True, "allow_skip": True,
            "payload": {"step": i},
            "answer": None if i < 20 else {"choice": ["Brief"]},
            "answered_by": None if i < 20 else "tap",
            "answered_at": None if i < 20 else now - i * 30,
            "audit_log": [],
        }
        for i in range(60)
    ]
    (tm / "bot-cards.json").write_text(json.dumps({"cards": cards}), encoding="utf-8")

    page_md = "# Synthetic Briefing\n\n" + ("- Key observation with verified detail and context.\n" * 40)
    pages = [
        {
            "id": f"page-{i:04d}", "bot_id": bot_ids[i % len(bot_ids)][0],
            "session_id": f"comp-{i:04d}", "title": f"Synthetic Report #{i:04d}",
            "markdown": page_md,
            "summary": f"Summary line 1 for report #{i:04d}\nSummary line 2",
            "citations": ["https://example.invalid/source-1", "https://example.invalid/source-2"],
            "created_at": now - i * 300,
        }
        for i in range(40)
    ]
    (tm / "bot-pages.json").write_text(json.dumps({"pages": pages}), encoding="utf-8")

    routines = [
        {
            "id": f"rt-{i:02d}", "name": f"Synthetic Routine {i:02d}",
            "kind": "cron", "schedule": "0 4 1 1 *", "prompt": f"Run synthetic check #{i:02d}",
            "bot_id": bot_ids[i % len(bot_ids)][0], "mode": "keep", "created_by": "user",
            "enabled": i < 12, "notify": True, "run_count": i, "created_at": "2026-01-01T00:00:00Z",
        }
        for i in range(16)
    ]
    (tm / "computer-routines.json").write_text(json.dumps(routines), encoding="utf-8")

    watch_dir = tm / "watch-store"
    watch_dir.mkdir(parents=True, exist_ok=True)
    for r in range(12):
        rid, bid = f"rt-{r:02d}", bot_ids[r % len(bot_ids)][0]
        runs = [
            {
                "id": f"wr-{r:02d}-{k:02d}", "routine_id": rid, "bot_id": bid,
                "trigger": "schedule",
                "started_at": now - (r * 30 + k) * 600 - 12,
                "ended_at": now - (r * 30 + k) * 600,
                "sources": ["https://example.invalid/feed.xml"],
                "calls": 1, "scanned": 20, "new_items": k % 3,
                "cheap_dropped": 15, "model_scored": 5, "kept_alert": 0,
                "kept_digest": k % 2, "outcome": "silent" if k % 2 == 0 else "digest",
            }
            for k in range(25)
        ]
        (watch_dir / f"{rid}.json").write_text(
            json.dumps({"seen": [], "cursors": {}, "pending_digest": [], "runs": runs}),
            encoding="utf-8",
        )

    assets = web_dir / "assets"
    assets.mkdir(parents=True, exist_ok=True)
    (web_dir / "index.html").write_text(
        "<!doctype html><html><head><title>Taskmaster</title></head>"
        '<body><div id="root"></div><script type="module" src="/assets/app-abc12345.js"></script></body></html>',
        encoding="utf-8",
    )
    js_body = ("export function chunk(n){return n*2+1;}\n" * 6000).encode("utf-8")
    (assets / "app-abc12345.js").write_bytes(js_body)
    (assets / "app-abc12345.js.gz").write_bytes(gzip.compress(js_body))
    (assets / "app-abc12345.js.br").write_bytes(gzip.compress(js_body)[:4096])
    return "comp-0000"


def wait_for_health(port: int, timeout_s: float = 20.0) -> float:
    deadline = time.perf_counter() + timeout_s
    while time.perf_counter() < deadline:
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=1.0)
        try:
            conn.request("GET", "/api/health")
            resp = conn.getresponse()
            resp.read()
            if resp.status == 200:
                return time.perf_counter()
        except OSError:
            pass
        finally:
            conn.close()
        time.sleep(0.002)
    raise RuntimeError(f"daemon on port {port} did not answer /api/health within {timeout_s}s")


def read_pairing_code(proc: subprocess.Popen[str], timeout_s: float = 10.0) -> str:
    code_box: list[str] = []

    def reader() -> None:
        assert proc.stdout is not None
        for line in proc.stdout:
            m = re.search(r"\bcode\s+([A-Z0-9-]+)", line)
            if m and not code_box:
                code_box.append(m.group(1))

    threading.Thread(target=reader, daemon=True).start()
    deadline = time.perf_counter() + timeout_s
    while time.perf_counter() < deadline:
        if code_box:
            return code_box[0]
        if proc.poll() is not None:
            raise RuntimeError(f"process exited early with code {proc.returncode}")
        time.sleep(0.005)
    raise RuntimeError("did not observe pairing code on stdout")


def pair(port: int, code: str) -> str:
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5.0)
    try:
        body = json.dumps({"code": code, "label": "bench", "kind": "machine"})
        conn.request("POST", "/api/pair", body=body, headers={"Content-Type": "application/json"})
        resp = conn.getresponse()
        raw = resp.read()
        if resp.status != 200:
            raise RuntimeError(f"pair failed: {resp.status} {raw!r}")
        return json.loads(raw)["token"]
    finally:
        conn.close()


def bench_endpoint(port: int, path: str, headers: dict[str, str], concurrency: int, total: int) -> dict[str, object]:
    per_worker = max(1, total // concurrency)
    latencies: list[float] = []
    statuses: set[int] = set()
    sizes: list[int] = []
    etag: list[str] = []
    encoding: list[str] = []
    lock = threading.Lock()

    def worker() -> None:
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=15.0)
        l_lat, l_sizes, l_stat = [], [], set()
        l_etag = l_enc = None
        try:
            for _ in range(per_worker):
                t0 = time.perf_counter()
                conn.request("GET", path, headers=headers)
                resp = conn.getresponse()
                data = resp.read()
                l_lat.append((time.perf_counter() - t0) * 1000.0)
                l_stat.add(resp.status)
                l_sizes.append(len(data))
                l_etag = l_etag or resp.getheader("ETag")
                l_enc = l_enc or resp.getheader("Content-Encoding")
        finally:
            conn.close()
        with lock:
            latencies.extend(l_lat)
            statuses.update(l_stat)
            sizes.extend(l_sizes)
            if l_etag and not etag:
                etag.append(l_etag)
            if l_enc and not encoding:
                encoding.append(l_enc)

    if concurrency == 1:
        worker()
    else:
        with concurrent.futures.ThreadPoolExecutor(max_workers=concurrency) as ex:
            for f in [ex.submit(worker) for _ in range(concurrency)]:
                f.result()

    return {
        "first_ms": round(latencies[0], 3) if latencies else 0.0,
        "p50_ms": round(percentile(latencies, 50), 3),
        "p95_ms": round(percentile(latencies, 95), 3),
        "max_ms": round(max(latencies) if latencies else 0.0, 3),
        "mean_ms": round(statistics.mean(latencies) if latencies else 0.0, 3),
        "statuses": sorted(statuses),
        "bytes": sizes[0] if sizes else 0,
        "etag": etag[0] if etag else None,
        "encoding": encoding[0] if encoding else None,
        "n": len(latencies),
    }


def read_sse_events(port: int, path: str, timeout_s: float = 15.0, stop: set[str] | None = None) -> list[tuple[float, str, str]]:
    """Read SSE frames from an unbuffered socket, returning (perf_counter_ts, event_name, data)."""
    stop = stop or {"idle", "done"}
    s = socket.create_connection(("127.0.0.1", port), timeout=timeout_s)
    events: list[tuple[float, str, str]] = []
    try:
        req = f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/event-stream\r\nConnection: close\r\n\r\n"
        s.sendall(req.encode("ascii"))
        raw_buf = bytearray()
        headers_done = is_chunked = False
        text_buf, ev_name, ev_data = "", "message", []

        def feed(chunk: str, ts: float) -> bool:
            nonlocal text_buf, ev_name, ev_data
            text_buf += chunk
            while "\n" in text_buf:
                line, text_buf = text_buf.split("\n", 1)
                line = line.rstrip("\r")
                if line == "":
                    if ev_data:
                        events.append((ts, ev_name, "\n".join(ev_data)))
                        done_now = ev_name in stop
                        ev_name, ev_data = "message", []
                        if done_now:
                            return True
                    ev_name = "message"
                elif line.startswith("event:"):
                    ev_name = line[6:].strip()
                elif line.startswith("data:"):
                    ev_data.append(line[5:].lstrip(" "))
            return False

        while True:
            data = s.recv(4096)
            ts = time.perf_counter()
            if not data:
                break
            raw_buf.extend(data)
            if not headers_done:
                sep = raw_buf.find(b"\r\n\r\n")
                if sep < 0:
                    continue
                hdrs = bytes(raw_buf[:sep]).decode("latin-1").splitlines()
                del raw_buf[: sep + 4]
                headers_done = True
                if not hdrs or "200" not in hdrs[0]:
                    raise RuntimeError(f"SSE HTTP error on {path}: {hdrs[0] if hdrs else ''}")
                is_chunked = any(h.lower().startswith("transfer-encoding:") and "chunked" in h.lower() for h in hdrs[1:])
            if is_chunked:
                eof = False
                while True:
                    idx = raw_buf.find(b"\r\n")
                    if idx < 0:
                        break
                    size_hex = raw_buf[:idx].decode("ascii", errors="replace").split(";", 1)[0].strip()
                    if not size_hex:
                        del raw_buf[: idx + 2]
                        continue
                    n = int(size_hex, 16)
                    if n == 0:
                        eof = True
                        break
                    if len(raw_buf) < idx + 2 + n + 2:
                        break
                    payload = bytes(raw_buf[idx + 2 : idx + 2 + n])
                    del raw_buf[: idx + 2 + n + 2]
                    if feed(payload.decode("utf-8", errors="replace"), ts):
                        return events
                if eof:
                    break
            else:
                payload = bytes(raw_buf)
                raw_buf.clear()
                if feed(payload.decode("utf-8", errors="replace"), ts):
                    break
    finally:
        s.close()
    return events


def measure_fixture_streaming(fixture_bin: Path, project: Path, env_base: dict[str, str], delay_ms: int = 15) -> dict[str, object]:
    """Measure token-to-socket latency against examples/ui_fixture with FIXTURE_DELAY_MS."""
    port = free_port()
    stream_pairs = 15
    env = {**env_base, "FIXTURE_DELAY_MS": str(delay_ms), "FIXTURE_STREAM": str(stream_pairs), "TASKMASTER_OFFLINE": "1"}
    proc = subprocess.Popen([str(fixture_bin), str(project), str(port)], env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    try:
        code = read_pairing_code(proc, timeout_s=10.0)
        wait_for_health(port, timeout_s=10.0)
        token = pair(port, code)

        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10.0)
        try:
            body = json.dumps({
                "plan": {
                    "contracts": [],
                    "pages": [{"id": "home", "route": "/", "owned_glob": "app/home/**", "cites": [], "brief": "Build home."}],
                    "estimate": {"tokens": 0, "usd": 0},
                },
                "yes": True, "runtime_checks": False,
                "roles": {"master": "grok", "mid": "grok", "worker": "grok", "reviewer": "grok", "verifier": "grok"},
            })
            conn.request("POST", "/api/runs", body=body, headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
            resp = conn.getresponse()
            raw = resp.read()
            if resp.status not in (200, 202):
                raise RuntimeError(f"POST /api/runs failed: {resp.status} {raw!r}")
            run_id = json.loads(raw)["id"]
        finally:
            conn.close()

        events = read_sse_events(port, f"/api/runs/{run_id}/stream?token={token}", timeout_s=15.0, stop={"idle"})
        anchor_ts: float | None = None
        tokens: list[tuple[float, str]] = []
        for ts, ev_name, data in events:
            if ev_name != "agent":
                continue
            try:
                obj = json.loads(data)
            except json.JSONDecodeError:
                continue
            kind = obj.get("kind")
            if anchor_ts is None:
                if kind == "permission" and obj.get("tool") == "Bash":
                    anchor_ts = ts
                continue
            if kind in ("text", "thought"):
                txt = obj.get("text", "")
                if "weighing step " in txt or "line " in txt:
                    tokens.append((ts, txt))
            elif kind == "tool":
                break

        delays: list[float] = []
        flushes = 0
        last_ts: float | None = None
        if anchor_ts is not None and tokens:
            frag = 0
            for ts, txt in tokens:
                if last_ts is None or (ts - last_ts) > 0.001:
                    flushes += 1
                    last_ts = ts
                for _ in range(max(1, txt.count("weighing step ") + txt.count("line "))):
                    frag += 1
                    delays.append(max(0.0, (ts - (anchor_ts + (frag * delay_ms) / 1000.0)) * 1000.0))
        gaps = [(b - a) * 1000.0 for a, b in zip([t for t, _ in tokens], [t for t, _ in tokens[1:]])]
        return {
            "fixture_delay_ms": delay_ms,
            "stream_pairs": stream_pairs,
            "run_stream": {
                "sse_events": len(tokens),
                "distinct_flushes": flushes,
                "delay_p50_ms": round(percentile(delays, 50), 2) if delays else None,
                "delay_p95_ms": round(percentile(delays, 95), 2) if delays else None,
                "delay_max_ms": round(max(delays), 2) if delays else None,
                "max_gap_ms": round(max(gaps), 2) if gaps else None,
            },
        }
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=3)


def main() -> int:
    default_target = os.environ.get("CARGO_TARGET_DIR", str(Path(__file__).resolve().parents[2] / "target"))
    parser = argparse.ArgumentParser(description="Benchmark tm-daemon performance.")
    parser.add_argument("--target-dir", default=default_target, help="Cargo target dir with debug/tm-daemon")
    parser.add_argument("--sessions", type=int, default=300)
    parser.add_argument("--idle-secs", type=float, default=15.0)
    parser.add_argument("--c1-reqs", type=int, default=30)
    parser.add_argument("--c8-reqs", type=int, default=80)
    parser.add_argument("--fixture-delay-ms", type=int, default=15)
    parser.add_argument("--json-out", type=Path, default=None)
    parser.add_argument("--skip-idle", action="store_true")
    parser.add_argument("--skip-fixture", action="store_true")
    args = parser.parse_args()

    target = Path(args.target_dir) / "debug"
    src_daemon = target / "tm-daemon"
    src_fixture = target / "examples" / "ui_fixture"
    if not src_daemon.is_file():
        print(f"error: {src_daemon} not found; build tm-daemon first", file=sys.stderr)
        return 2
    if not args.skip_fixture and not src_fixture.is_file():
        print(f"error: {src_fixture} not found; build example ui_fixture first", file=sys.stderr)
        return 2

    tmp = Path(tempfile.mkdtemp(prefix="tm-daemon-bench-"))
    proc: subprocess.Popen[str] | None = None
    try:
        bin_dir = tmp / "bin"
        bin_dir.mkdir()
        daemon_bin = bin_dir / "tm-daemon"
        shutil.copy2(src_daemon, daemon_bin)
        fixture_bin = bin_dir / "ui_fixture"
        if not args.skip_fixture:
            shutil.copy2(src_fixture, fixture_bin)

        home, state, data, project, web_dir = tmp / "home", tmp / "state", tmp / "data", tmp / "project", tmp / "web"
        for d in (home, state, data):
            d.mkdir()
        sample_sid = seed_home(home, project, web_dir, sessions_count=args.sessions)
        hist_bytes = (home / ".taskmaster" / "computer-history.json").stat().st_size

        env = {"PATH": "/usr/bin:/bin", "HOME": str(home), "XDG_STATE_HOME": str(state), "XDG_DATA_HOME": str(data), "TASKMASTER_HOLD": "off"}
        for k in ("DISPLAY", "WAYLAND_DISPLAY", "XDG_CURRENT_DESKTOP", "DESKTOP_SESSION", "TZ"):
            if k in os.environ:
                env[k] = os.environ[k]

        port = free_port()
        t_start = time.perf_counter()
        proc = subprocess.Popen(
            [str(daemon_bin), "serve", str(project), "--bind", f"127.0.0.1:{port}", "--web", str(web_dir)],
            env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
        )
        startup_ms = round((wait_for_health(port) - t_start) * 1000.0, 2)
        token = pair(port, read_pairing_code(proc))
        auth = {"Authorization": f"Bearer {token}"}

        endpoints = [
            ("GET /api/bots", "/api/bots", auth),
            ("GET /api/computer/sessions", "/api/computer/sessions", auth),
            ("GET /api/inbox/bots", "/api/inbox/bots?offset=0", auth),
            ("GET /api/computer/routines", "/api/computer/routines", auth),
            ("GET /api/computer/status", "/api/computer/status", auth),
            ("GET /api/computer/sessions/{id}", f"/api/computer/sessions/{sample_sid}", auth),
            ("GET /api/bots/{id}/cards", "/api/bots/taskmaster-pa/cards", auth),
            ("GET /api/bots/{id}/pages", "/api/bots/taskmaster-pa/pages", auth),
            ("GET /assets/app-abc12345.js", "/assets/app-abc12345.js", {"Accept-Encoding": "br, gzip"}),
        ]

        results: dict[str, dict[str, object]] = {}
        for label, path, hdrs in endpoints:
            c1 = bench_endpoint(port, path, hdrs, 1, args.c1_reqs)
            c8 = bench_endpoint(port, path, hdrs, 8, args.c8_reqs)
            results[label] = {"c1": c1, "c8": c8}
            if c1.get("etag") and label in ("GET /api/computer/sessions", "GET /api/computer/routines"):
                cond = {**hdrs, "If-None-Match": str(c1["etag"])}
                results[f"{label} (304)"] = {
                    "c1": bench_endpoint(port, path, cond, 1, args.c1_reqs),
                    "c8": bench_endpoint(port, path, cond, 8, args.c8_reqs),
                }

        idle_report: dict[str, object] = {}
        if not args.skip_idle:
            time.sleep(2.0)
            cpu0, child0, vol0 = proc_stat_snapshot(proc.pid)
            t0 = time.perf_counter()
            time.sleep(args.idle_secs)
            elapsed = time.perf_counter() - t0
            cpu1, child1, vol1 = proc_stat_snapshot(proc.pid)
            d_self, d_child = max(0.0, cpu1 - cpu0), max(0.0, child1 - child0)
            d_tot = d_self + d_child
            idle_report = {
                "window_secs": round(elapsed, 2),
                "self_cpu_ms": round(d_self, 2),
                "child_cpu_ms": round(d_child, 2),
                "cpu_ms": round(d_tot, 2),
                "cpu_pct": round((d_tot / (elapsed * 1000.0)) * 100.0, 4),
                "voluntary_ctxt_switches": sum(max(0, c - vol0.get(tid, 0)) for tid, c in vol1.items()),
            }

        proc.send_signal(signal.SIGTERM)
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=3)
        proc = None

        fixture_report: dict[str, object] = {}
        if not args.skip_fixture:
            fproj = tmp / "fixture_project"
            init_git_repo(fproj, "# Fixture\n")
            fixture_report = measure_fixture_streaming(fixture_bin, fproj, env, delay_ms=args.fixture_delay_ms)

        summary = {
            "seeded_sessions": args.sessions, "history_file_bytes": hist_bytes,
            "startup_first_answer_ms": startup_ms, "endpoints": results,
            "idle": idle_report, "streaming": fixture_report,
        }

        print(f"Seeded {args.sessions} sessions ({hist_bytes / (1024 * 1024):.2f} MiB computer-history.json)")
        print(f"Startup to first 200 OK (/api/health): {startup_ms:.2f} ms\n")
        print(f"{'Endpoint':<36} {'first':>8} {'c=1 p50':>9} {'c=1 p95':>9} {'c=8 p50':>9} {'c=8 p95':>9} {'bytes':>8}  notes")
        print("-" * 106)
        for label, row in results.items():
            c1, c8 = row["c1"], row["c8"]
            notes = []
            if c1["statuses"] != [200] or c8["statuses"] != [200]:
                notes.append(f"status={c1['statuses']}/{c8['statuses']}")
            if c1.get("encoding"):
                notes.append(f"enc={c1['encoding']}")
            if c1.get("etag"):
                notes.append("etag")
            print(
                f"{label:<36} {c1['first_ms']:>7.2f}m {c1['p50_ms']:>8.2f}m {c1['p95_ms']:>8.2f}m "
                f"{c8['p50_ms']:>8.2f}m {c8['p95_ms']:>8.2f}m {c1['bytes']:>8}  {' '.join(notes)}"
            )
        if idle_report:
            print(
                f"\nIdle ({idle_report['window_secs']}s): total CPU={idle_report['cpu_ms']} ms "
                f"(self={idle_report['self_cpu_ms']} ms, child={idle_report['child_cpu_ms']} ms, "
                f"{idle_report['cpu_pct']}%), voluntary_ctxt_switches={idle_report['voluntary_ctxt_switches']}"
            )
        if isinstance(fixture_report.get("run_stream"), dict):
            rs = fixture_report["run_stream"]
            print(
                f"\nStreaming fixture (FIXTURE_DELAY_MS={args.fixture_delay_ms}): "
                f"events={rs.get('sse_events')} flushes={rs.get('distinct_flushes')}, "
                f"delay p50={rs.get('delay_p50_ms')}ms p95={rs.get('delay_p95_ms')}ms "
                f"max={rs.get('delay_max_ms')}ms (max_gap={rs.get('max_gap_ms')}ms)"
            )
        if args.json_out:
            args.json_out.parent.mkdir(parents=True, exist_ok=True)
            args.json_out.write_text(json.dumps(summary, indent=2), encoding="utf-8")
        return 0
    finally:
        if proc is not None and proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=3)
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())

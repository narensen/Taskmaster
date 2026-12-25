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
    self_ms = 0.0
    child_ms = 0.0
    try:
        raw = Path(f"/proc/{pid}/stat").read_text(encoding="utf-8")
        rest = raw.rsplit(")", 1)[1].split()
        # Fields 14..17 are utime(11), stime(12), cutime(13), cstime(14).
        # Kernel /proc/<pid>/stat includes accumulated CPU of exited threads.
        self_ms = (int(rest[11]) + int(rest[12])) * 1000.0 / ticks
        child_ms = (int(rest[13]) + int(rest[14])) * 1000.0 / ticks
    except OSError:
        pass
    vol_by_tid: dict[int, int] = {}
    task_dir = Path(f"/proc/{pid}/task")
    if task_dir.is_dir():
        for tid_path in task_dir.iterdir():
            try:
                tid = int(tid_path.name)
                for line in (tid_path / "status").read_text(encoding="utf-8").splitlines():
                    if line.startswith("voluntary_ctxt_switches:"):
                        vol_by_tid[tid] = int(line.split(":", 1)[1].strip())
                        break
            except (OSError, ValueError):
                pass
    return self_ms, child_ms, vol_by_tid


def diff_voluntary_switches(before: dict[int, int], after: dict[int, int]) -> int:
    total = 0
    for tid, count in after.items():
        prev = before.get(tid, 0)
        if count > prev:
            total += count - prev
    return total


def seed_home(home: Path, project: Path, web_dir: Path, sessions_count: int = 300) -> str:
    """Seed synthetic bots, 300 sessions (40 steps + long replies), cards, pages, routines, watch-store, and static assets."""
    tm = home / ".taskmaster"
    tm.mkdir(parents=True, exist_ok=True)

    # Minimal git repo for project directory.
    project.mkdir(parents=True, exist_ok=True)
    subprocess.run(["git", "init", "-q"], cwd=project, check=True)
    subprocess.run(["git", "config", "user.name", "Bench"], cwd=project, check=True)
    subprocess.run(["git", "config", "user.email", "bench@example.invalid"], cwd=project, check=True)
    (project / "README.md").write_text("# Synthetic Benchmark Project\n", encoding="utf-8")
    subprocess.run(["git", "add", "README.md"], cwd=project, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=project, check=True)

    now = int(time.time())
    bot_ids = [
        ("taskmaster-pa", "Taskmaster", True, "chad-pa"),
        ("bot-research", "Researcher", False, "custom"),
        ("bot-ops", "Ops Desk", False, "custom"),
        ("bot-writer", "Writer", False, "custom"),
        ("bot-scout", "Feed Scout", False, "custom"),
        ("bot-coder", "Code Helper", False, "custom"),
    ]

    bots = []
    for idx, (bid, name, builtin, cat) in enumerate(bot_ids):
        bots.append({
            "id": bid,
            "name": name,
            "tagline": f"Synthetic assistant {idx}",
            "description": f"Benchmark bot {name} for read throughput testing.",
            "avatar": "/icon.png" if builtin else "nova",
            "model_3d": "chad" if builtin else "lumi",
            "colors": {
                "primary": "#F4F4F6",
                "secondary": "#18181E",
                "accent": "#FFFFFF",
                "eyes": "#111116",
                "bg": "transparent",
                "finish": "glossy",
            },
            "category": cat,
            "builtin": builtin,
            "pinned": idx < 2,
            "harness": "",
            "model": "",
            "desktop_mode": "",
            "greeting": f"Hello from {name}.",
            "instructions": f"Assist with synthetic benchmark tasks for {name}.",
            "capabilities": ["computer", "browser", "docs", "memory", "routines", "web", "code", "team"],
            "starters": ["Summarize updates", "Check inbox"],
            "skills": [],
            "custom_mcps": [],
            "voice": "",
            "auto_speak": False,
            "onboarding": {"state": "done", "step": 2, "answers": [], "asked_at": now - 3600},
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": f"2026-01-02T00:00:{idx:02d}Z",
        })
    (tm / "bots.json").write_text(json.dumps({"bots": bots}), encoding="utf-8")

    # 300 finished sessions, each with 40 steps and a ~4 KB reply.
    long_para = (
        "Completed synthetic benchmark verification across all planned checkpoints. "
        "Each step validated structured outputs, checked file invariants, and summarized "
        "intermediate observations cleanly without invoking any external service. "
    )
    long_reply = "\n\n".join(f"Section {k}: {long_para * 2}" for k in range(1, 10))
    sessions = []
    for i in range(sessions_count):
        bid, bname, _, _ = bot_ids[i % len(bot_ids)]
        created = now - (i + 1) * 180
        finished = created + 45
        steps = [
            {
                "result_received": True,
                "seq": s + 1,
                "ts": created + s,
                "agent": "main" if s % 4 != 3 else "worker-1",
                "tool": ["web_search", "browser_read", "file_read", "doc_build"][s % 4],
                "summary": f"Step {s + 1} for session {i:04d}: inspected synthetic artifact payload #{s + 1} and recorded structured verification metadata.",
                "ok": True,
            }
            for s in range(40)
        ]
        sessions.append({
            "id": f"comp-{i:04d}",
            "bot_id": bid,
            "bot_name": bname,
            "bot_avatar": "/icon.png" if bid == "taskmaster-pa" else "nova",
            "task": f"Synthetic benchmark task #{i:04d}: review quarterly notes, compile action items, and verify all deliverables.",
            "harness": "grok",
            "model": "grok-4",
            "status": "done",
            "created_at": created,
            "parent_session_id": f"comp-{i + len(bot_ids):04d}" if i + len(bot_ids) < sessions_count else None,
            "agents": [
                {
                    "id": "main",
                    "name": "Main Agent",
                    "role": "coordinator",
                    "task": f"Coordinate synthetic task #{i:04d}",
                    "harness": "grok",
                    "model": "grok-4",
                    "status": "done",
                    "activity": [f"Completed phase {p}" for p in range(1, 9)],
                    "report": long_reply[:800],
                }
            ],
            "steps": steps,
            "handoff": None,
            "final_reply": f"Reply for session comp-{i:04d}.\n\n{long_reply}",
            "error": None,
            "verification": {
                "verified": True,
                "action_count": 40,
                "mutating_actions": 2,
                "typed_or_sent": False,
                "post_action_screen": False,
                "note": "All 40 synthetic steps succeeded.",
                "checked": [{"text": "Report written.", "state": "confirmed"}],
            },
            "attachments": [],
            "artifacts": [],
            "ui_previews": [],
            "stream_text": "",
            "stream_thought": "",
            "chain_depth": 0,
            "input_tokens": 12400,
            "output_tokens": 2100,
            "cache_read_tokens": 8000,
            "cache_write_tokens": 0,
            "cost_usd": 0.02,
            "is_inline": False,
            "job": {
                "status_line": "Done",
                "milestones": [
                    {"seq": 1, "ts": created + 5, "text": "Gathered sources", "kind": "progress"},
                    {"seq": 2, "ts": finished, "text": "Finished summary", "kind": "done"},
                ],
                "asides": [],
                "steers": [],
            },
            "origin": "user",
            "notices": [],
            "finished_at": finished,
        })
    (tm / "computer-history.json").write_text(json.dumps(sessions), encoding="utf-8")

    # 60 cards (20 open + 40 answered).
    cards = []
    for i in range(60):
        bid = bot_ids[i % len(bot_ids)][0]
        is_open = i < 20
        cards.append({
            "id": f"card-{i:04d}",
            "bot_id": bid,
            "session_id": f"comp-{i:04d}",
            "kind": "question" if i % 2 == 0 else "result",
            "created_at": now - i * 60,
            "status": "open" if is_open else "answered",
            "prompt": f"Synthetic card prompt #{i:04d} for {bid}: confirm preferred summary format.",
            "options": ["Brief", "Detailed", "Bullet points"],
            "multi": False,
            "allow_custom": True,
            "allow_skip": True,
            "payload": {"step": i},
            "answer": None if is_open else {"choice": ["Brief"]},
            "answered_by": None if is_open else "tap",
            "answered_at": None if is_open else now - i * 30,
            "audit_log": [],
        })
    (tm / "bot-cards.json").write_text(json.dumps({"cards": cards}), encoding="utf-8")

    # 40 private bot pages.
    page_md = "# Synthetic Briefing\n\n" + ("- Key observation with verified detail and context.\n" * 40)
    pages = []
    for i in range(40):
        bid = bot_ids[i % len(bot_ids)][0]
        pages.append({
            "id": f"page-{i:04d}",
            "bot_id": bid,
            "session_id": f"comp-{i:04d}",
            "title": f"Synthetic Report #{i:04d}",
            "markdown": page_md,
            "summary": f"Summary line 1 for report #{i:04d}\nSummary line 2",
            "citations": ["https://example.invalid/source-1", "https://example.invalid/source-2"],
            "created_at": now - i * 300,
        })
    (tm / "bot-pages.json").write_text(json.dumps({"pages": pages}), encoding="utf-8")

    # 16 routines (scheduled on Jan 1 04:00 so they do not fire during benchmark, while exercising cron calc).
    routines = []
    for i in range(16):
        bid = bot_ids[i % len(bot_ids)][0]
        routines.append({
            "id": f"rt-{i:02d}",
            "name": f"Synthetic Routine {i:02d}",
            "kind": "cron",
            "schedule": "0 4 1 1 *",
            "prompt": f"Run synthetic check #{i:02d}",
            "bot_id": bid,
            "mode": "keep",
            "created_by": "user",
            "enabled": i < 12,
            "notify": True,
            "run_count": i,
            "created_at": "2026-01-01T00:00:00Z",
        })
    (tm / "computer-routines.json").write_text(json.dumps(routines), encoding="utf-8")

    # 12 watch-store files with 25 runs each (300 runs total on disk).
    watch_dir = tm / "watch-store"
    watch_dir.mkdir(parents=True, exist_ok=True)
    for r in range(12):
        rid = f"rt-{r:02d}"
        bid = bot_ids[r % len(bot_ids)][0]
        runs = [
            {
                "id": f"wr-{r:02d}-{k:02d}",
                "routine_id": rid,
                "bot_id": bid,
                "trigger": "schedule",
                "started_at": now - (r * 30 + k) * 600 - 12,
                "ended_at": now - (r * 30 + k) * 600,
                "sources": ["https://example.invalid/feed.xml"],
                "calls": 1,
                "scanned": 20,
                "new_items": k % 3,
                "cheap_dropped": 15,
                "model_scored": 5,
                "kept_alert": 0,
                "kept_digest": k % 2,
                "outcome": "silent" if k % 2 == 0 else "digest",
            }
            for k in range(25)
        ]
        (watch_dir / f"{rid}.json").write_text(
            json.dumps({"seen": [], "cursors": {}, "pending_digest": [], "runs": runs}),
            encoding="utf-8",
        )

    # Synthetic static frontend with hashed assets and precompressed .gz / .br files.
    assets = web_dir / "assets"
    assets.mkdir(parents=True, exist_ok=True)
    (web_dir / "index.html").write_text(
        "<!doctype html><html><head><title>Taskmaster</title>"
        '<link rel="stylesheet" href="/assets/style-def67890.css"></head>'
        '<body><div id="root"></div><script type="module" src="/assets/app-abc12345.js"></script></body></html>',
        encoding="utf-8",
    )
    js_body = ("export function chunk(n){return n*2+1;}\n" * 6000).encode("utf-8")
    js_path = assets / "app-abc12345.js"
    js_path.write_bytes(js_body)
    (assets / "app-abc12345.js.gz").write_bytes(gzip.compress(js_body))
    # Synthetic precompressed .br neighbour (raw bytes tested for Content-Encoding: br serving).
    (assets / "app-abc12345.js.br").write_bytes(gzip.compress(js_body)[:4096])

    css_body = (".card{display:flex;gap:8px;padding:12px;border-radius:8px;}\n" * 800).encode("utf-8")
    (assets / "style-def67890.css").write_bytes(css_body)
    (assets / "style-def67890.css.gz").write_bytes(gzip.compress(css_body))

    return "comp-0000"


def wait_for_health(port: int, timeout_s: float = 20.0) -> tuple[float, int]:
    deadline = time.perf_counter() + timeout_s
    while time.perf_counter() < deadline:
        conn = None
        try:
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=1.0)
            conn.request("GET", "/api/health")
            resp = conn.getresponse()
            _ = resp.read()
            if resp.status == 200:
                return time.perf_counter(), resp.status
        except OSError:
            pass
        finally:
            if conn is not None:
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

    t = threading.Thread(target=reader, daemon=True)
    t.start()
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


def bench_endpoint(
    port: int,
    path: str,
    headers: dict[str, str],
    concurrency: int,
    total_requests: int,
) -> dict[str, object]:
    per_worker = max(1, total_requests // concurrency)
    latencies: list[float] = []
    statuses: set[int] = set()
    sizes: list[int] = []
    etag_seen: list[str] = []
    encoding_seen: list[str] = []
    lock = threading.Lock()

    def worker() -> None:
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=15.0)
        local_lat: list[float] = []
        local_statuses: set[int] = set()
        local_sizes: list[int] = []
        local_etag = None
        local_enc = None
        try:
            for _ in range(per_worker):
                t0 = time.perf_counter()
                conn.request("GET", path, headers=headers)
                resp = conn.getresponse()
                data = resp.read()
                dt_ms = (time.perf_counter() - t0) * 1000.0
                local_lat.append(dt_ms)
                local_statuses.add(resp.status)
                local_sizes.append(len(data))
                if local_etag is None and resp.getheader("ETag"):
                    local_etag = resp.getheader("ETag")
                if local_enc is None and resp.getheader("Content-Encoding"):
                    local_enc = resp.getheader("Content-Encoding")
        finally:
            conn.close()
        with lock:
            latencies.extend(local_lat)
            statuses.update(local_statuses)
            sizes.extend(local_sizes)
            if local_etag and not etag_seen:
                etag_seen.append(local_etag)
            if local_enc and not encoding_seen:
                encoding_seen.append(local_enc)

    if concurrency == 1:
        worker()
    else:
        with concurrent.futures.ThreadPoolExecutor(max_workers=concurrency) as ex:
            futs = [ex.submit(worker) for _ in range(concurrency)]
            for f in futs:
                f.result()

    return {
        "first_ms": round(latencies[0], 3) if latencies else 0.0,
        "p50_ms": round(percentile(latencies, 50), 3),
        "p95_ms": round(percentile(latencies, 95), 3),
        "max_ms": round(max(latencies) if latencies else 0.0, 3),
        "mean_ms": round(statistics.mean(latencies) if latencies else 0.0, 3),
        "statuses": sorted(statuses),
        "bytes": sizes[0] if sizes else 0,
        "etag": etag_seen[0] if etag_seen else None,
        "encoding": encoding_seen[0] if encoding_seen else None,
        "n": len(latencies),
    }


def read_sse_events(
    port: int,
    path: str,
    timeout_s: float = 15.0,
    stop_events: set[str] | None = None,
) -> list[tuple[float, str, str]]:
    """Read SSE frames directly from an unbuffered socket, returning (perf_counter_ts, event_name, data)."""
    stop_events = stop_events or {"idle", "done"}
    s = socket.create_connection(("127.0.0.1", port), timeout=timeout_s)
    events: list[tuple[float, str, str]] = []
    try:
        req = (
            f"GET {path} HTTP/1.1\r\n"
            f"Host: 127.0.0.1:{port}\r\n"
            "Accept: text/event-stream\r\n"
            "Connection: close\r\n\r\n"
        )
        s.sendall(req.encode("ascii"))
        raw_buf = bytearray()
        headers_done = False
        is_chunked = False
        text_buf = ""
        ev_name = "message"
        ev_data: list[str] = []

        def feed_text(chunk_str: str, recv_ts: float) -> bool:
            nonlocal text_buf, ev_name, ev_data
            text_buf += chunk_str
            while "\n" in text_buf:
                line, text_buf = text_buf.split("\n", 1)
                line = line.rstrip("\r")
                if line == "":
                    if ev_data:
                        data_str = "\n".join(ev_data)
                        events.append((recv_ts, ev_name, data_str))
                        done_now = ev_name in stop_events
                        ev_name = "message"
                        ev_data = []
                        if done_now:
                            return True
                    ev_name = "message"
                elif line.startswith(":"):
                    continue
                elif line.startswith("event:"):
                    ev_name = line[6:].strip()
                elif line.startswith("data:"):
                    ev_data.append(line[5:].lstrip(" "))
            return False

        def drain_chunked(recv_ts: float) -> tuple[bool, bool]:
            """Decode all complete HTTP chunks currently in raw_buf. Returns (stop, eof)."""
            while True:
                idx = raw_buf.find(b"\r\n")
                if idx < 0:
                    return False, False
                size_hex = raw_buf[:idx].decode("ascii", errors="replace").split(";", 1)[0].strip()
                if not size_hex:
                    del raw_buf[: idx + 2]
                    continue
                n = int(size_hex, 16)
                if n == 0:
                    return False, True
                need = idx + 2 + n + 2
                if len(raw_buf) < need:
                    return False, False
                payload = bytes(raw_buf[idx + 2 : idx + 2 + n])
                del raw_buf[:need]
                if feed_text(payload.decode("utf-8", errors="replace"), recv_ts):
                    return True, False

        while True:
            data = s.recv(4096)
            recv_ts = time.perf_counter()
            if not data:
                break
            raw_buf.extend(data)
            if not headers_done:
                sep = raw_buf.find(b"\r\n\r\n")
                if sep < 0:
                    continue
                hdr_block = bytes(raw_buf[:sep]).decode("latin-1")
                del raw_buf[: sep + 4]
                headers_done = True
                first_line = hdr_block.splitlines()[0] if hdr_block else ""
                if "200" not in first_line:
                    raise RuntimeError(f"SSE HTTP error on {path}: {first_line}")
                is_chunked = any(
                    line.lower().startswith("transfer-encoding:") and "chunked" in line.lower()
                    for line in hdr_block.splitlines()[1:]
                )
            if is_chunked:
                stop, eof = drain_chunked(recv_ts)
                if stop or eof:
                    break
            else:
                payload = bytes(raw_buf)
                raw_buf.clear()
                if feed_text(payload.decode("utf-8", errors="replace"), recv_ts):
                    break
    finally:
        s.close()
    return events


def measure_fixture_streaming(
    fixture_bin: Path,
    project: Path,
    env_base: dict[str, str],
    delay_ms: int = 15,
    test_computer_stream: bool = False,
) -> dict[str, object]:
    """Measure token-to-socket latency against examples/ui_fixture with FIXTURE_DELAY_MS."""
    port = free_port()
    stream_pairs = 15
    env = dict(env_base)
    env["FIXTURE_DELAY_MS"] = str(delay_ms)
    env["FIXTURE_STREAM"] = str(stream_pairs)
    env["TASKMASTER_OFFLINE"] = "1"
    proc = subprocess.Popen(
        [str(fixture_bin), str(project), str(port)],
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    )
    try:
        code = read_pairing_code(proc, timeout_s=10.0)
        wait_for_health(port, timeout_s=10.0)
        token = pair(port, code)
        result: dict[str, object] = {"fixture_delay_ms": delay_ms, "stream_pairs": stream_pairs}

        # 1) Measure /api/runs/{id}/stream (scripted page build streaming via Live).
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10.0)
        try:
            plan = {
                "contracts": [],
                "pages": [
                    {
                        "id": "home",
                        "route": "/",
                        "owned_glob": "app/home/**",
                        "cites": [],
                        "brief": "Build home.",
                    }
                ],
                "estimate": {"tokens": 0, "usd": 0},
            }
            run_body = json.dumps({
                "plan": plan,
                "yes": True,
                "runtime_checks": False,
                "roles": {
                    "master": "grok",
                    "mid": "grok",
                    "worker": "grok",
                    "reviewer": "grok",
                    "verifier": "grok",
                },
            })
            conn.request(
                "POST",
                "/api/runs",
                body=run_body,
                headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
            )
            resp = conn.getresponse()
            raw = resp.read()
            if resp.status not in (200, 202):
                raise RuntimeError(f"POST /api/runs failed: {resp.status} {raw!r}")
            run_id = json.loads(raw)["id"]
        finally:
            conn.close()

        events = read_sse_events(port, f"/api/runs/{run_id}/stream?token={token}", timeout_s=15.0, stop_events={"idle"})
        # Scripted::run emits PermissionDecided("Bash", false), then `stream_pairs` (thought, text) pairs
        # spaced by `delay_ms` each. Measure token-to-socket delay relative to that anchor.
        anchor_ts: float | None = None
        stream_tokens: list[tuple[float, str]] = []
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
                    stream_tokens.append((ts, txt))
            elif kind == "tool":
                break

        delays_ms: list[float] = []
        distinct_flushes = 0
        last_flush_ts: float | None = None
        if anchor_ts is not None and stream_tokens:
            # Count individual fragments carried inside each (possibly coalesced) event.
            frag_idx = 0
            for ts, txt in stream_tokens:
                if last_flush_ts is None or (ts - last_flush_ts) > 0.001:
                    distinct_flushes += 1
                    last_flush_ts = ts
                # Each fragment contains either "weighing step " or "line ".
                count = txt.count("weighing step ") + txt.count("line ")
                for _ in range(max(1, count)):
                    frag_idx += 1
                    expected = anchor_ts + (frag_idx * delay_ms) / 1000.0
                    delays_ms.append(max(0.0, (ts - expected) * 1000.0))

        gaps_ms = [(b - a) * 1000.0 for a, b in zip([t for t, _ in stream_tokens], [t for t, _ in stream_tokens[1:]])]
        result["run_stream"] = {
            "sse_events": len(stream_tokens),
            "distinct_flushes": distinct_flushes,
            "delay_p50_ms": round(percentile(delays_ms, 50), 2) if delays_ms else None,
            "delay_p95_ms": round(percentile(delays_ms, 95), 2) if delays_ms else None,
            "delay_max_ms": round(max(delays_ms), 2) if delays_ms else None,
            "max_gap_ms": round(max(gaps_ms), 2) if gaps_ms else None,
        }

        # 2) Measure /api/computer/sessions/{id}/stream when enabled (uses ui_fixture's scripted harness).
        if test_computer_stream:
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10.0)
            try:
                sess_body = json.dumps({
                    "task": "Build page `home`",
                    "harness": "grok",
                })
                conn.request(
                    "POST",
                    "/api/computer/sessions",
                    body=sess_body,
                    headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
                )
                resp = conn.getresponse()
                raw = resp.read()
                if resp.status == 200:
                    sid = json.loads(raw)["id"]
                    c_events = read_sse_events(
                        port,
                        f"/api/computer/sessions/{sid}/stream?token={token}",
                        timeout_s=12.0,
                        stop_events={"done"},
                    )
                    c_anchor: float | None = None
                    c_tokens: list[tuple[float, str]] = []
                    for ts, name, data in c_events:
                        if c_anchor is None:
                            if name == "activity" and "Permission denied for `Bash`" in data:
                                c_anchor = ts
                            continue
                        if name in ("text_delta", "thought_delta"):
                            try:
                                obj = json.loads(data)
                                txt = obj.get("text") or obj.get("thought") or ""
                            except json.JSONDecodeError:
                                txt = ""
                            if "weighing step " in txt or "line " in txt:
                                c_tokens.append((ts, txt))
                        elif name == "step":
                            break
                    c_delays: list[float] = []
                    if c_anchor is not None and c_tokens:
                        frag_idx = 0
                        for ts, txt in c_tokens:
                            count = txt.count("weighing step ") + txt.count("line ")
                            for _ in range(max(1, count)):
                                frag_idx += 1
                                expected = c_anchor + (frag_idx * delay_ms) / 1000.0
                                c_delays.append(max(0.0, (ts - expected) * 1000.0))
                    c_gaps = [(b - a) * 1000.0 for a, b in zip([t for t, _ in c_tokens], [t for t, _ in c_tokens[1:]])]
                    result["computer_stream"] = {
                        "sse_events": len(c_tokens),
                        "delay_p50_ms": round(percentile(c_delays, 50), 2) if c_delays else None,
                        "delay_p95_ms": round(percentile(c_delays, 95), 2) if c_delays else None,
                        "delay_max_ms": round(max(c_delays), 2) if c_delays else None,
                        "max_gap_ms": round(max(c_gaps), 2) if c_gaps else None,
                    }
            except Exception as exc:
                result["computer_stream"] = {"skipped": str(exc)}
            finally:
                conn.close()

        return result
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=3)


def main() -> int:
    parser = argparse.ArgumentParser(description="Benchmark tm-daemon performance.")
    parser.add_argument(
        "--target-dir",
        default=os.environ.get("CARGO_TARGET_DIR", "/home/naren/Documents/Taskmaster/target/fast"),
        help="Cargo target directory containing debug/tm-daemon and debug/examples/ui_fixture",
    )
    parser.add_argument("--sessions", type=int, default=300, help="Number of seeded sessions (default 300)")
    parser.add_argument("--idle-secs", type=float, default=20.0, help="Idle CPU window in seconds (default 20)")
    parser.add_argument("--c1-reqs", type=int, default=30, help="Requests per endpoint at c=1")
    parser.add_argument("--c8-reqs", type=int, default=80, help="Requests per endpoint at c=8")
    parser.add_argument("--fixture-delay-ms", type=int, default=15, help="FIXTURE_DELAY_MS for ui_fixture")
    parser.add_argument("--json-out", type=Path, default=None, help="Optional path to save JSON report")
    parser.add_argument("--skip-idle", action="store_true", help="Skip the 20s idle CPU measurement")
    parser.add_argument("--skip-fixture", action="store_true", help="Skip the ui_fixture streaming measurement")
    parser.add_argument("--computer-stream", action="store_true", help="Also measure /api/computer/sessions/{id}/stream on ui_fixture")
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

        home = tmp / "home"
        state = tmp / "state"
        data = tmp / "data"
        project = tmp / "project"
        web_dir = tmp / "web"
        home.mkdir()
        state.mkdir()
        data.mkdir()

        sample_session_id = seed_home(home, project, web_dir, sessions_count=args.sessions)
        hist_bytes = (home / ".taskmaster" / "computer-history.json").stat().st_size

        env = {
            "PATH": "/usr/bin:/bin",
            "HOME": str(home),
            "XDG_STATE_HOME": str(state),
            "XDG_DATA_HOME": str(data),
            "TASKMASTER_HOLD": "off",
        }
        for k in ("DISPLAY", "WAYLAND_DISPLAY", "XDG_CURRENT_DESKTOP", "DESKTOP_SESSION", "TZ"):
            if k in os.environ:
                env[k] = os.environ[k]

        port = free_port()
        t_start = time.perf_counter()
        proc = subprocess.Popen(
            [
                str(daemon_bin),
                "serve",
                str(project),
                "--bind",
                f"127.0.0.1:{port}",
                "--web",
                str(web_dir),
            ],
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
        )
        t_ready, _ = wait_for_health(port, timeout_s=20.0)
        startup_ms = round((t_ready - t_start) * 1000.0, 2)
        code = read_pairing_code(proc, timeout_s=10.0)
        token = pair(port, code)

        auth_headers = {"Authorization": f"Bearer {token}"}
        endpoints = [
            ("GET /api/bots", "/api/bots", auth_headers),
            ("GET /api/computer/sessions", "/api/computer/sessions", auth_headers),
            ("GET /api/inbox/bots", "/api/inbox/bots?offset=0", auth_headers),
            ("GET /api/computer/routines", "/api/computer/routines", auth_headers),
            ("GET /api/computer/status", "/api/computer/status", auth_headers),
            ("GET /api/computer/sessions/{id}", f"/api/computer/sessions/{sample_session_id}", auth_headers),
            ("GET /api/bots/{id}/cards", "/api/bots/taskmaster-pa/cards", auth_headers),
            ("GET /api/bots/{id}/pages", "/api/bots/taskmaster-pa/pages", auth_headers),
            ("GET /assets/app-abc12345.js", "/assets/app-abc12345.js", {"Accept-Encoding": "br, gzip"}),
        ]

        results: dict[str, dict[str, object]] = {}
        for label, path, hdrs in endpoints:
            c1 = bench_endpoint(port, path, hdrs, concurrency=1, total_requests=args.c1_reqs)
            c8 = bench_endpoint(port, path, hdrs, concurrency=8, total_requests=args.c8_reqs)
            results[label] = {"c1": c1, "c8": c8}
            if label == "GET /api/computer/sessions" and c1.get("etag"):
                cond_hdrs = {**hdrs, "If-None-Match": str(c1["etag"])}
                c1_304 = bench_endpoint(port, path, cond_hdrs, concurrency=1, total_requests=args.c1_reqs)
                c8_304 = bench_endpoint(port, path, cond_hdrs, concurrency=8, total_requests=args.c8_reqs)
                results["GET /api/computer/sessions (304)"] = {"c1": c1_304, "c8": c8_304}

        idle_report: dict[str, object] = {}
        if not args.skip_idle:
            time.sleep(2.0)
            cpu0, child0, vol0 = proc_stat_snapshot(proc.pid)
            t0 = time.perf_counter()
            time.sleep(args.idle_secs)
            elapsed = time.perf_counter() - t0
            cpu1, child1, vol1 = proc_stat_snapshot(proc.pid)
            delta_self = max(0.0, cpu1 - cpu0)
            delta_child = max(0.0, child1 - child0)
            delta_total = delta_self + delta_child
            idle_report = {
                "window_secs": round(elapsed, 2),
                "self_cpu_ms": round(delta_self, 2),
                "child_cpu_ms": round(delta_child, 2),
                "cpu_ms": round(delta_total, 2),
                "cpu_pct": round((delta_total / (elapsed * 1000.0)) * 100.0, 4),
                "voluntary_ctxt_switches": diff_voluntary_switches(vol0, vol1),
            }

        # Stop main daemon cleanly before fixture test.
        proc.send_signal(signal.SIGTERM)
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=3)
        proc = None

        fixture_report: dict[str, object] = {}
        if not args.skip_fixture:
            fixture_proj = tmp / "fixture_project"
            fixture_proj.mkdir()
            subprocess.run(["git", "init", "-q"], cwd=fixture_proj, check=True)
            subprocess.run(["git", "config", "user.name", "Bench"], cwd=fixture_proj, check=True)
            subprocess.run(["git", "config", "user.email", "bench@example.invalid"], cwd=fixture_proj, check=True)
            (fixture_proj / "README.md").write_text("# Fixture\n", encoding="utf-8")
            subprocess.run(["git", "add", "README.md"], cwd=fixture_proj, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=fixture_proj, check=True)
            fixture_report = measure_fixture_streaming(
                fixture_bin,
                fixture_proj,
                env,
                delay_ms=args.fixture_delay_ms,
                test_computer_stream=args.computer_stream,
            )

        summary = {
            "seeded_sessions": args.sessions,
            "history_file_bytes": hist_bytes,
            "startup_first_answer_ms": startup_ms,
            "endpoints": results,
            "idle": idle_report,
            "streaming": fixture_report,
        }

        print(f"Seeded {args.sessions} sessions ({hist_bytes / (1024 * 1024):.2f} MiB computer-history.json)")
        print(f"Startup to first 200 OK (/api/health): {startup_ms:.2f} ms")
        print()
        print(f"{'Endpoint':<34} {'first':>8} {'c=1 p50':>9} {'c=1 p95':>9} {'c=8 p50':>9} {'c=8 p95':>9} {'bytes':>8}  notes")
        print("-" * 104)
        for label, data_row in results.items():
            c1 = data_row["c1"]
            c8 = data_row["c8"]
            notes = []
            if c1["statuses"] != [200] or c8["statuses"] != [200]:
                notes.append(f"status={c1['statuses']}/{c8['statuses']}")
            if c1.get("encoding"):
                notes.append(f"enc={c1['encoding']}")
            if c1.get("etag"):
                notes.append("etag")
            print(
                f"{label:<34} {c1['first_ms']:>7.2f}m {c1['p50_ms']:>8.2f}m {c1['p95_ms']:>8.2f}m "
                f"{c8['p50_ms']:>8.2f}m {c8['p95_ms']:>8.2f}m {c1['bytes']:>8}  {' '.join(notes)}"
            )
        if idle_report:
            print()
            print(
                f"Idle ({idle_report['window_secs']}s): total CPU={idle_report['cpu_ms']} ms "
                f"(self={idle_report['self_cpu_ms']} ms, child={idle_report['child_cpu_ms']} ms, "
                f"{idle_report['cpu_pct']}%), voluntary_ctxt_switches={idle_report['voluntary_ctxt_switches']}"
            )
        if fixture_report:
            print()
            print(f"Streaming fixture (FIXTURE_DELAY_MS={args.fixture_delay_ms}):")
            rs = fixture_report.get("run_stream")
            if isinstance(rs, dict):
                print(
                    f"  /api/runs/{{id}}/stream: events={rs.get('sse_events')} flushes={rs.get('distinct_flushes')}, "
                    f"token-to-socket delay p50={rs.get('delay_p50_ms')}ms p95={rs.get('delay_p95_ms')}ms "
                    f"max={rs.get('delay_max_ms')}ms (max_gap={rs.get('max_gap_ms')}ms)"
                )
            cs = fixture_report.get("computer_stream")
            if isinstance(cs, dict):
                if "skipped" in cs:
                    print(f"  /api/computer/sessions/{{id}}/stream: skipped ({cs['skipped']})")
                else:
                    print(
                        f"  /api/computer/sessions/{{id}}/stream: events={cs.get('sse_events')}, "
                        f"token-to-socket delay p50={cs.get('delay_p50_ms')}ms p95={cs.get('delay_p95_ms')}ms "
                        f"max={cs.get('delay_max_ms')}ms (max_gap={cs.get('max_gap_ms')}ms)"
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

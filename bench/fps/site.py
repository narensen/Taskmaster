"""The built app with made-up data: 120 long turns, and four bots that stream 60 tokens a second each on request."""
import json, mimetypes, re, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

NOW = int(time.time())
WORDS = "the build finished and every check passed so I wrote the summary and sent it to the team before the standup began".split()
CODE = "```ts\nexport function total(rows: Row[]) {\n  return rows.reduce((sum, row) => sum + row.amount, 0);\n}\n```"
TABLE = "| Item | Owner | State |\n| --- | --- | --- |\n" + "\n".join(f"| Task {i} | Priya | done |" for i in range(6))
streaming = threading.Event()


def text(n):
    para = " ".join(WORDS[(n + i) % len(WORDS)] for i in range(70))
    return f"## Result {n}\n\n{para}.\n\n- **First** point about `{n}`\n- Second point\n- Third, with a [link](https://example.com/{n})\n\n{[CODE, TABLE, para][n % 3]}\n\n{para}."


def bot(i, name, builtin=False):
    return dict(id=i, name=name, tagline="Helps", description="", avatar="", model_3d="nova", category="custom", builtin=builtin, pinned=builtin, harness="", model="", desktop_mode="",
                greeting="Hello", instructions="", capabilities=[], starters=[], created_at="2026-01-01T00:00:00Z", updated_at="2026-01-01T00:00:00Z")


BOTS = [bot("taskmaster-pa", "Taskmaster", True), bot("scout-bot", "Scout"), bot("coder-bot", "Coder"), bot("ops-bot", "Ops")] + [bot(f"b{i}", f"Helper {i}") for i in range(8)]


def session(n, bot_id="taskmaster-pa", status="done"):
    running = status == "running"
    return dict(id=f"{'live' if running else 's'}-{n}", bot_id=bot_id, bot_name="x", task=f"Please do job number {n} and tell me", origin="user", harness="claude", model="m", status=status,
                created_at=NOW - (0 if running else (200 - n) * 900), parent_session_id=None, agents=[],
                steps=[dict(seq=i, ts=NOW, agent="main", tool="computer_files", summary=f"Read file {i}", ok=True) for i in range(1, 13)],
                handoff=None, latest_screen=None, final_reply="" if running else text(n), stream_text="", stream_thought="", error=None, limit=None, notices=[],
                verification=None if running else dict(checked=[dict(state="confirmed", text="The file is there.")]))


DONE = [session(n) for n in range(100)] + [session(n, "scout-bot") for n in range(100, 120)]
LIVE = [session(900 + i, b, "running") for i, b in enumerate(["taskmaster-pa", "scout-bot", "coder-bot", "ops-bot"])]


def sessions():
    return DONE + (LIVE if streaming.is_set() else [])


def summary(s):
    keep = "id bot_id bot_name origin notices task harness model status created_at parent_session_id error handoff verification".split()
    return {**{k: s[k] for k in keep}, "agent_count": 0, "step_count": len(s["steps"])}


def serve(dist):
    class H(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"
        def log_message(self, *a): pass
        def send(self, body, kind="application/json"):
            body = body if isinstance(body, bytes) else json.dumps(body).encode()
            self.send_response(200); self.send_header("Content-Type", kind); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
        def do_POST(self):
            self.rfile.read(int(self.headers.get("Content-Length") or 0))
            if self.path == "/bench/stream-on": streaming.set()
            if self.path == "/bench/stream-off": streaming.clear()
            self.send({"ok": True})
        def do_GET(self):
            p = self.path.split("?")[0]
            if p.endswith("/stream"): return self.stream(p)
            if p.startswith("/api/"): return self.send(self.api(p))
            f = dist / p.lstrip("/")
            f = f if f.is_file() else dist / "index.html"
            self.send(f.read_bytes(), mimetypes.guess_type(f.name)[0] or "application/octet-stream")
        def api(self, p):
            if p == "/api/bots": return dict(bots=BOTS, avatars=[], capabilities=[], default_bot_id="taskmaster-pa")
            if p == "/api/computer/sessions": return dict(sessions=[summary(s) for s in sessions()])
            if m := re.fullmatch(r"/api/computer/sessions/([^/]+)", p): return next((s for s in DONE + LIVE if s["id"] == m[1]), DONE[0])
            if p.startswith("/api/inbox/bots"): return dict(bots=[], cards=[], open_count=0, watch_runs=[])
            if p.endswith("/cards"): return dict(cards=[])
            if p.endswith("/pages"): return dict(pages=[])
            if p == "/api/computer/routines": return dict(routines=[])
            if p == "/api/computer/status": return dict(enabled=True, mode="virtual")
            return {}
        def stream(self, p):
            sid = p.split("/")[-2]
            self.send_response(200); self.send_header("Content-Type", "text/event-stream"); self.send_header("Connection", "close"); self.end_headers()
            def ev(name, data): self.wfile.write(f"event: {name}\ndata: {json.dumps(data)}\n\n".encode()); self.wfile.flush()
            try:
                ev("snapshot", next(s for s in LIVE if s["id"] == sid))
                body = "\n\n".join(text(i) for i in range(12)).split(" ")
                for i in range(100000):
                    if not streaming.is_set(): break
                    ev("text_delta", dict(kind="text_delta", text=body[i % len(body)] + " "))
                    if i % 40 == 39: ev("step", dict(kind="step", seq=100 + i // 40, tool="computer_files", summary=f"Read more {i}", ok=True))
                    time.sleep(1 / 60)
            except (BrokenPipeError, ConnectionResetError, StopIteration): pass
            self.close_connection = True
    s = ThreadingHTTPServer(("127.0.0.1", 0), H); s.daemon_threads = True
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return s.server_address[1]

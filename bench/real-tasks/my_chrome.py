"""A real Chrome with the Taskmaster extension in it, standing in for the person's own."""
import json
import os
import shutil
import signal
import subprocess
import tempfile
import time
from pathlib import Path

EXTENSION = Path(__file__).resolve().parents[2] / "extension"


class MyChrome:
    def __init__(self, base, token, home):
        found = next((b for b in ("google-chrome", "google-chrome-stable", "chromium") if shutil.which(b)), None)
        if not found:
            raise SystemExit("--my-chrome needs Chrome")
        self.profile = tempfile.mkdtemp(prefix="tm-real-chrome-")
        to_r, self.to = os.pipe()
        self.back, back_w = os.pipe()
        # Chrome reads commands on descriptor 3 and answers on 4.
        self.proc = subprocess.Popen(
            ["bash", "-c", f'exec 3<&{to_r} 4>&{back_w}; exec "$@"', "-", found, "--headless=new", "--no-first-run", "--no-default-browser-check",
             "--remote-debugging-pipe", "--enable-unsafe-extension-debugging", f"--user-data-dir={self.profile}", "about:blank"],
            # Its Downloads folder is the throwaway one.
            env={**os.environ, "HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")}, pass_fds=(to_r, back_w), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        os.close(to_r)
        os.close(back_w)
        self.n, self.buf = 0, b""
        ext = self.cdp("Extensions.loadUnpacked", path=str(EXTENSION))["id"]
        for _ in range(80):
            worker = next((t for t in self.cdp("Target.getTargets")["targetInfos"] if t["type"] == "service_worker" and ext in t["url"]), None)
            if worker:
                break
            time.sleep(0.1)
        session = self.cdp("Target.attachToTarget", targetId=worker["targetId"], flatten=True)["sessionId"]
        settings = json.dumps({"daemonUrl": base, "token": token})
        self.cdp("Runtime.evaluate", session, expression=f"chrome.storage.local.set({settings}).then(() => connectStream())")

    def cdp(self, method, session=None, **params):
        self.n += 1
        msg = {"id": self.n, "method": method, "params": params, **({"sessionId": session} if session else {})}
        os.write(self.to, json.dumps(msg).encode() + b"\0")
        while True:
            while b"\0" not in self.buf:
                got = os.read(self.back, 65536)
                if not got:
                    raise SystemExit("Chrome went away")
                self.buf += got
            one, self.buf = self.buf.split(b"\0", 1)
            reply = json.loads(one)
            if reply.get("id") == self.n:
                if "error" in reply:
                    raise SystemExit(f"{method}: {reply['error']}")
                return reply["result"]

    def stop(self):
        try:
            os.killpg(self.proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        self.proc.wait()
        shutil.rmtree(self.profile, ignore_errors=True)

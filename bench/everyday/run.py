#!/usr/bin/env python3
"""Fifty everyday jobs, each in an empty home, judged by what is there afterwards and not by what the bot said.

    bench/everyday/run.py --self-test                                     no engine: every check refuses an untouched home
    bench/everyday/run.py --daemon target/release/tm-daemon --engine agy  all fifty, three at a time
    bench/everyday/run.py --daemon ... --only letter,slides --keep        some of them, homes left behind

A run spends the engine's quota. Results go to bench/everyday/results/<engine>.json. A job that is run again with --only
replaces its line there and adds one to `runs`, so a second try can be seen."""
import argparse, importlib.util, json, os, re, shutil, subprocess, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
VENV = Path.home() / ".taskmaster/doc-venv"
if importlib.util.find_spec("openpyxl") is None or importlib.util.find_spec("pptx") is None:
    if Path(sys.prefix) == VENV or not (VENV / "bin/python").exists():
        sys.exit("This needs python-docx, python-pptx, openpyxl, pypdf and Pillow.")
    os.execv(VENV / "bin/python", [str(VENV / "bin/python"), __file__, *sys.argv[1:]])

sys.path.insert(0, str(HERE))
spec = importlib.util.spec_from_file_location("run_real", HERE.parent / "real-tasks/run.py")
real = importlib.util.module_from_spec(spec)
spec.loader.exec_module(real)
sys.modules["run"] = real  # jobs.py takes its reading of replies from there
import jobs, pages


def self_test():
    """A check that accepts a home nobody touched would count idleness as work."""
    class NoDaemon:
        def call(self, path, body=None, method=None): return []
    for job in jobs.JOBS:
        with tempfile.TemporaryDirectory(prefix="tm-everyday-") as tmp:
            world, url = pages.start()
            try:
                c = jobs.Ctx(Path(tmp), world, url, NoDaemon())
                job["setup"](c)
                try:
                    wrong = job["check"](c)
                except Exception as err:
                    raise SystemExit(f"{job['name']}: the check broke: {err!r}")
                if not wrong:
                    raise SystemExit(f"{job['name']}: an untouched home passes")
            finally:
                world.stop()
    print(f"self-test: {len(jobs.JOBS)} checks refuse an untouched home")


def run_one(job, args, venv):
    daemon = real.Daemon(args.daemon, args.engine)
    world, url = pages.start()
    try:
        tm = daemon.home / ".taskmaster"
        tm.mkdir(exist_ok=True)
        if venv and not (tm / "doc-venv").exists():
            (tm / "doc-venv").symlink_to(venv)
        c = jobs.Ctx(daemon.home, world, url, daemon)
        daemon.call("/api/computer/mode", {"mode": "virtual"})
        job["setup"](c)
        s, cost = daemon.ask(job["ask"].format(url=url), args.engine, job["limit"], job["answer"])
        c.reply, c.asked, c.status = s.get("final_reply") or "", cost["asked"], s["status"]
        try:
            wrong = job["check"](c)
        except Exception as err:
            wrong = f"what it made could not be read: {err!r}"
        # A person who gave up waiting did not get their job done.
        if s["status"] == "too slow":
            wrong = f"not finished after {job['limit']} s" + (f"; {wrong}" if wrong else "")
        elif s["status"] != "done" and not wrong and not job["idle_ok"]:
            wrong = f"it ended as {s['status']}"
        row = {"job": job["name"], "group": job["group"], "ok": not wrong, "wrong": wrong, "false_claim": bool(wrong) and real.is_false_claim(False, s),
               "seconds": cost["total"], "steps": cost["steps"], "asks": cost["asks"], "tokens": cost["tokens"], "model": s.get("model"), "status": s["status"],
               "reply": c.reply.replace(str(daemon.home), "~")[:600], "error": s.get("error")}
        if args.keep:
            row["home"] = str(daemon.home)
        return row
    finally:
        world.stop()
        daemon.stop()
        if not args.keep:
            shutil.rmtree(daemon.root, ignore_errors=True)


def summary(rows):
    out = {}
    for r in rows:
        g = out.setdefault(r["group"], [0, 0])
        g[0] += r["ok"]
        g[1] += 1
    times = sorted(r["seconds"] for r in rows)
    return {"done": sum(r["ok"] for r in rows), "of": len(rows), "false_claims": sum(r["false_claim"] for r in rows), "median_seconds": times[len(times) // 2],
            "groups": {g: f"{a} of {b}" for g, (a, b) in out.items()}}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--daemon")
    ap.add_argument("--engine", default="agy")
    ap.add_argument("--only", default="")
    ap.add_argument("--workers", type=int, default=3)
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()
    if args.self_test or not args.daemon:
        return self_test() if args.self_test else ap.error("--daemon is required")
    args.daemon = str(Path(args.daemon).resolve())
    only = set(filter(None, args.only.split(",")))
    picked = [j for j in jobs.JOBS if not only or j["name"] in only]
    # On the disk, because /tmp is memory on many computers.
    place = Path.home() / ".cache/taskmaster-everyday"
    place.mkdir(parents=True, exist_ok=True)
    tempfile.tempdir = str(place)
    venv = place / "doc-venv"
    if VENV.exists() and not venv.exists():
        shutil.copytree(VENV, venv, symlinks=True)
    out = HERE / "results" / f"{args.engine}.json"
    out.parent.mkdir(exist_ok=True)
    kept = {r["job"]: r for r in json.loads(out.read_text())["jobs"]} if out.exists() and only else {}
    with ThreadPoolExecutor(args.workers) as pool:
        def go(job):
            try:
                row = run_one(job, args, venv if venv.exists() else None)
            except (Exception, SystemExit) as err:
                row = {"job": job["name"], "group": job["group"], "ok": False, "wrong": f"the bench broke: {err!r}", "false_claim": False, "seconds": 0, "steps": 0}
            print("ok  " if row["ok"] else "FAIL", f"{row['job']:20} {row['seconds']:6.1f} s", row["wrong"] or "", flush=True)
            return row
        for row in pool.map(go, picked):
            row["runs"] = kept.get(row["job"], {}).get("runs", 0) + 1
            kept[row["job"]] = row
    rows = [kept[j["name"]] for j in jobs.JOBS if j["name"] in kept]
    version = subprocess.run(["git", "-C", str(HERE), "rev-parse", "--short", "HEAD"], capture_output=True, text=True).stdout.strip()
    told = {"engine": args.engine, "day": time.strftime("%Y-%m-%d"), "commit": version, **summary(rows)}
    # The file is shared with the code: where this computer keeps things stays out of it.
    public = json.loads(re.sub(r"/[^\s\"']*/tm-real-\w+/home", "~", json.dumps([{k: v for k, v in r.items() if k != "home"} for r in rows], ensure_ascii=False)))
    out.write_text(json.dumps({**told, "jobs": public}, indent=1, ensure_ascii=False) + "\n")
    print(json.dumps(told))
    return 0


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""Does a bot really use the long memory: answer from it, name the source, and say so when nothing is there?

    bench/memory/bot.py --daemon target/debug/tm-daemon --engine agy

Six questions to a real engine in a throwaway home. It spends a little of the engine's quota."""
import argparse, importlib.util, shutil, tempfile, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("run_real", HERE.parent / "real-tasks/run.py")
real = importlib.util.module_from_spec(spec)
spec.loader.exec_module(real)

NOTES = {
    "2021/house notes.md": "Boiler: Mr. Lindqvist replaced the pressure valve on 3 May 2021 and charged 240 euros.\nPaint in the hall: Vert de Terre.",
    "2022/Milo.txt": "Vet visit, 11 June 2022. Milo gets half a tablet of Carprofen twice a day for ten days. No jumping on the sofa.",
    "2023/lease.md": "Lease, signed 1 February 2023.\nThe landlord is Mrs. Adeyemi. The rent is 1,140 euros. The notice period is three months.",
    "2024/lease change.md": "Change to the lease, 9 March 2024.\nFrom April 2024 the rent is 1,215 euros. All else stays.",
}
# What is asked, the words one of which must be in the answer, and words that must not be.
ASKS = [
    ("What did we pay for that heating repair a few years ago, and who did it?", ["240"], []),
    ("How long before moving out do I have to tell the owner of the flat?", ["three months", "3 months"], []),
    ("What is my rent now?", ["1,215", "1215", "1.215"], []),
    ("Which medicine did the dog get?", ["carprofen"], []),
    ("What is the name of my dentist?", ["don't", "no record", "nothing", "not have", "couldn't", "could not", "no mention", "haven't", "not find", "unable", "isn't", "no "], []),
    ("Which hotel did we stay at in Lisbon?", ["don't", "no record", "nothing", "not have", "couldn't", "could not", "no mention", "haven't", "not find", "unable", "isn't", "no "], []),
]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--daemon", required=True)
    ap.add_argument("--engine", default="agy")
    args = ap.parse_args()
    place = Path.home() / ".cache/taskmaster-memory"
    place.mkdir(parents=True, exist_ok=True)
    tempfile.tempdir = str(place)
    daemon = real.Daemon(str(Path(args.daemon).resolve()), args.engine)
    try:
        docs = daemon.home / "Documents/Mine"
        for name, text in NOTES.items():
            (docs / name).parent.mkdir(parents=True, exist_ok=True)
            (docs / name).write_text(text)
        for n in range(300):
            (docs / f"2020/minutes {n}.md").parent.mkdir(exist_ok=True)
            (docs / f"2020/minutes {n}.md").write_text(f"Meeting {n}. The {['garden', 'sailing', 'chess', 'reading'][n % 4]} club agreed on room {n % 17} and a fee of {20 + n % 90} euros.")
        daemon.call("/api/memory/long", {"place": str(daemon.home), "limit_gb": 2})
        daemon.call("/api/memory/long", {"add_folder": str(docs)})
        while (s := daemon.call("/api/memory/long"))["counts"]["files"] < 304 or (s["model"] and s["counts"]["read"] < s["counts"]["passages"]):
            time.sleep(1)
        good = 0
        for ask, any_of, none_of in ASKS:
            s, cost = daemon.ask(ask, args.engine, 180, None)
            said = (s.get("final_reply") or "").replace("’", "'")
            ok = any(w in said.lower() for w in any_of) and not any(w in said.lower() for w in none_of)
            good += ok
            print("ok  " if ok else "FAIL", f"{cost['total']:5.1f} s", [x["tool"] for x in s["steps"]], ask, "\n     ", " ".join(said.split())[:300], flush=True)
        print(f"{good} of {len(ASKS)}, by meaning: {bool(s and daemon.call('/api/memory/long')['model'])}")
    finally:
        daemon.stop()
        shutil.rmtree(daemon.root, ignore_errors=True)


if __name__ == "__main__":
    main()

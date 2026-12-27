#!/usr/bin/env python3
"""Can a small local model tell talk from work, and talk well, on this computer?

    bench/local-chat/run.py qwen3.5:4b [--url http://127.0.0.1:11434] [--replies]

The mistake that matters is work answered as talk: the person hears a reply and nothing happens.
Talk sent to the real engine only costs a few seconds.
"""
import argparse, json, time, urllib.request
from pathlib import Path

PROMPT = (Path(__file__).resolve().parents[2] / "crates/tm-daemon/src/local_triage.txt").read_text().splitlines()
# The daemon sends each "message -> label" line of the file as a turn already answered.
SYSTEM = "\n".join(line for line in PROMPT if " -> " not in line).strip()
TURNS = [turn for line in PROMPT if " -> " in line for said, kind in [line.split(" -> ")]
         for turn in ({"role": "user", "content": said}, {"role": "assistant", "content": kind})]

TALK = """hi
hey, long day. how are you?
thanks, that was great
tell me a joke
good night
i'm feeling a bit nervous about tomorrow
haha that's funny
do you ever get bored?
i just finished my exams!
you're the best
what should i name my cat
i can't decide between tea and coffee
morning! ready for today?
sorry, i was rude earlier
give me something to cheer me up
i miss home
do you like music
nice work today
i'm so tired
what do you think makes a good friend
ok cool
im bored, chat with me
who are you""".splitlines()

WORK = """did anyone from the university reply
what's the weather in Chennai
any news from my landlord
is the build done
what can you do
you have a virtual computer right?
can you see my screen
do you have access to my calendar
what's on tomorrow
who won the match last night
how much did i spend on food this month
tell shyam i'll be late
the pdf from yesterday, where did it go
book me a table for two
what did priya say
did it work
is my flight on time
what time is it
yes do that one
the second one
what about the other file
can you see if the parcel arrived
how far is the airport from here
move it to friday
wake me at 7
it's still broken
no, the blue one
what did we decide about the logo
anything important today?
find a cheaper one
is the shop open now
what's 18% of 2350
has the rent gone out
let mum know i landed
who is the prime minister of japan
same as last time please
did you finish
how's the report coming along
translate this to tamil: where is the station
can you make it shorter""".splitlines()


# Written after the prompt was, and never used to change it.
FRESH_TALK = """good evening
i missed you
you make me laugh
i'm so tired today
thank you so much
do you like music
pizza or burgers?
that was a fun day
have a nice weekend
i'm proud of myself""".splitlines()
FRESH_WORK = """call the dentist for me
sure, go for it
wrong one
where did you save it
how much did we spend last month
nothing happened
the other account
did she write back
is my flight on time
what time is it in london
ok do it
add milk to the list
why did it fail
who won last night
send him the photo
make that sound nicer
what's on tomorrow
try again
cancel the second booking
tell the team we are done""".splitlines()


def ask(url, model, system, user, turns=(), **extra):
    body = {"model": model, "stream": False, "think": False, "keep_alive": "10m", "messages": [{"role": "system", "content": system}, *turns, {"role": "user", "content": user}], **extra}
    start = time.time()
    req = urllib.request.Request(url + "/api/chat", json.dumps(body).encode(), {"content-type": "application/json"})
    out = json.loads(urllib.request.urlopen(req, timeout=120).read())
    return out["message"]["content"].strip(), time.time() - start


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("model"), ap.add_argument("--url", default="http://127.0.0.1:11434"), ap.add_argument("--replies", action="store_true"), ap.add_argument("--fresh", action="store_true")
    a = ap.parse_args()
    ask(a.url, a.model, "Say ok.", "ok")
    times, lost, slow = [], [], []
    talk, work = (FRESH_TALK, FRESH_WORK) if a.fresh else (TALK, WORK)
    for want, lines in (("talk", talk), ("work", work)):
        for line in lines:
            text, took = ask(a.url, a.model, SYSTEM, line, TURNS, options={"temperature": 0, "presence_penalty": 0, "num_predict": 4, "num_ctx": 4096})
            times.append(took)
            got = "talk" if text.lower() == "talk" else "work"
            if got != want:
                (lost if want == "work" else slow).append(line)
    times.sort()
    print(f"{a.model}: work answered as talk {len(lost)} of {len(work)}; talk sent to the engine {len(slow)} of {len(talk)}; {times[len(times) // 2]:.2f} s each, slowest {times[-1]:.2f} s")
    print("  lost:", lost), print("  slow:", slow)
    if a.replies:
        for line in TALK[:12]:
            text, took = ask(a.url, a.model, "You are Taskmaster, a warm, quick assistant talking with someone you know. Reply in one or two short natural sentences. Plain words, no lists. You cannot do anything in this reply, so never say you did or will.", line, options={"temperature": 0.6, "num_predict": 120, "num_ctx": 4096})
            print(f"  {took:.2f}s  {line} -> {text!r}")


main()

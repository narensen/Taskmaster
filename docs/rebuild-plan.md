# Rebuild: a bot that finishes things

Goal: you message a teammate. It answers fast, keeps working when you leave, uses your real computer and
accounts, and comes back only when it is done or needs you. You never see a model name, a harness, a PATH error or
an internal prompt.

## Why

Of 147 real jobs in the December logs, 90 finished, 31 were cancelled and 26 failed: 39% did not finish. The scripted
tests all passed. Causes found in the code:

| Cause | Where |
| --- | --- |
| Every message cold-starts a CLI. Sessions can be resumed, but only coding runs do it | `computer_team.rs` `drive_session` |
| Adapter ids (`antigravity`) are saved, but only short names (`agy`) resolve, so a promise ran on the wrong CLI and died | `tm-harness` `harness()` |
| 30 turns kept across all bots; the last 6 passed on, clipped to 500 characters | `MAX_SESSIONS`, `build_history_context` |
| No switch to another provider on quota, sign-in or a missing CLI | `drive_session` |
| A 3B model with no tools answered requests and claimed actions | `is_pure_small_talk` |
| String rules discard a good reply as "Goal unverified" | `goal_check` |
| Scheduler prompts appear as if the person typed them | session has no origin |
| Home is a directory page; 28,678 lines of CSS with 735 `!important` | `web/src` |

## Principles

1. One conversation per bot. It does not end and is not forgotten.
2. The bot owns the outcome: retry, switch engine, try another route. If it stops, say what was done and what is needed.
3. No theatre. Never claim an action that did not happen. No canned echo of the request.
4. A promise is an object. It is kept, or the person is told why not.
5. Outbound actions (send, post, pay, delete) need a yes. Everything else happens.
6. Two places matter: the conversation, and what needs you.
7. Progress is measured on real tasks.

## Work packages

**E. Engine** (`computer_team.rs`, `tm-harness`): alias-safe provider names, per-bot resumable sessions with a stable work
folder, failover across claude, codex, agy and grok, longer history, honest completion, `origin` and `title` on a session.
Mail and account tasks never fail over to openrouter or opencode on their own.

**T. Trust and promises** (`computer_logs.rs`, `log.rs`, `scheduler.rs`, `notify.rs`, `bots.rs`, `bot_cards.rs`): redact secrets where logs
and history are written, 0600 files, tests never touch real state, preflight and retry for scheduled work, catch-up after
sleep, a failure always reaches the person, no duplicate or oddly named bots.

**F. Front end** (`web/src/next`): a new shell with its own small stylesheet. The old app stays reachable for coding until ported.

**Q. Quality**: a real-task suite with outcome checks, run before a release. Gate: 85% of tasks done, zero false claims.

## Contract between engine and front end

Additive fields on a session (`ComputerSession` and its summary). Clients must cope when they are missing.

- `origin`: `"user"` (default), `"promise"` (scheduler or watch) or `"bot"` (another bot).
- `title`: short text for non-user origins, for example the routine's name. When `origin` is not `user`, never render `task`.
- `notices`: `[{ "at": unix, "text": "..." }]`, plain sentences such as "Switched engine because the first one reached its limit."
- `ack_line` is no longer sent.

Everything else keeps today's routes and stream events.

## Design direction

> 27 Dec 2026: the look is now the 3D islands in `DESIGN.md`. Where this section asks for restraint (no gradients, warm paper everywhere, a flat character at the head), `DESIGN.md` wins. The rules about truth, state, keyboard use and both themes still hold.

The app opens in a conversation with Taskmaster, not in a directory. Its three ideas:

- **Rooms.** Each bot has a room tinted by its own colour. Its character stands at the head of the conversation and shows its true
  state: at rest, working, waiting for you, stopped. Selecting another bot changes the room.
- **The window.** While a bot uses a browser or the screen, its live view opens beside the conversation, large enough to read.
  "Take over" and "Hand back" sit on it. It closes into a receipt when the work ends.
- **The day line.** One thin line per room: what was finished, now, and what is promised next with its time. It makes autonomy
  visible without a calendar.

Rules: status is plain text, no pills. Bare glyph icons. No emoji, gradients, glass or card grids. Engine names appear only
under Settings. Light and dark are both designed. Motion shows state changes only and respects reduced motion. Every sentence
on screen must be true.

## Navigation

Rail: the bots, then Needs you, then Promises. At the foot: Settings. Studio (coding) opens from Ctrl+K. Connectors, models, devices, memory and
voice live inside Settings. Research, Knowledge, Swarm and Race stay reachable from Studio until they are folded in or removed.

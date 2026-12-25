# Checked results, and bots that come to you

Two features built at the same time by separate people. This page is the contract between them. Read `AGENTS.md` and the
principles in `docs/rebuild-plan.md` first: every sentence on screen must be true, outbound actions need a tap, no theatre.

## A. "Is it really done?" (engine)

Today `goal_check` and `compute_verification` in `computer_team.rs` guess from tool names. Look at the result instead.

- New module `crates/tm-daemon/src/outcome.rs`. It takes the request, the reply, the steps and the start time, and looks at the
  world without any model call: a file the bot says it made or moved exists, is not empty and changed during this run; a
  promise it says it set is in the routine store, enabled, with that time; a message it says it sent left a receipt.
- A receipt for a send comes from what the browser shows after the press that `commit_gate.rs` let through (the text is now in
  the conversation or a sent notice appeared, and the box is empty). No receipt means "not confirmed". It never means "send again".
- In the person's Chrome the extension reads the page beside its scripts, so a site that forbids eval is read too. The page
  scripts are one copy, `extension/commit.js` and `extension/look.js`. A run keeps to its own tab.
- For a connected account the service's own answer is the receipt, also for a draft sent later from the Inbox: the result is
  added under the reply that made the draft. A broken line is "could not tell"; an error answer is "not sent".
- For an app on the person's desktop, `desktop_look.rs` reads the window in front over the accessibility bus. An app that says
  nothing there is read off the screen: the words left the place where they were typed and stand somewhere else.
- Three results for each thing looked at: confirmed, missing, could not tell. Could not tell is never shown as failure or success.
- Something missing gets one more turn through the existing `recovery` path, naming exactly what is missing. A send, a
  payment or a deletion is never repeated. If it is still missing, the person is told what is and is not done.
- A plain answer or small talk costs nothing extra. The check adds under 300 ms to a job, and is bounded by what this run touched.
- `strict_verification` keeps its meaning.

`ComputerVerification` gains `checked: [{ "text": string, "state": "confirmed" | "missing" | "unknown" }]`, default empty,
at most 6. `text` is one plain sentence for a person: "budget.xlsx is in Documents, 14 KB." No tool names, no secrets.

## B. Bots that come to you (scheduler)

- New module `crates/tm-daemon/src/checkins.rs`, driven by the existing scheduler tick. No new polling loop.
- **Morning catch-up.** Once a day at a chosen time the default bot posts a short message in its conversation, written from
  stored state with no model call: what finished since the last one, what needs the person, what failed, what is promised
  today. At most five lines. Nothing to say means no message. After sleep it is posted late once, never twice.
- **Waiting for a reply.** New `computer_schedule` action `follow_up` with `who`, `about`, `where` and `until`. It is stored as a
  `ComputerRoutine` with `follow_up: { who, about, where, until }`, so Promises lists it and it can be removed there. It looks
  every 30 minutes at most, by reading only. Nothing new: the run leaves no message, no notification and no trace in the
  conversation. An answer: the bot says so and may offer a draft; it never sends. Then the follow-up ends. At `until` with no
  answer it says that once and ends. The bot sets one only when the person asked or agreed.
- A silent run is marked by the engine replying exactly `NOTHING_NEW`. That word must never reach a person.
- A follow-up says someone replied only when the engine's first line is `REPLY_FOUND`. `CANNOT_LOOK`, or anything else, is a
  failed look: it is tried again once, then the person is told once that it could not be checked.
- Quiet hours and a daily limit cover everything a bot starts on its own. Held messages are kept in full in the
  conversation without a notification, and join the next catch-up. Approvals and
  failures of things the person asked for are not limited.

`ComputerSettings` gains `checkins_enabled` (default false), `checkin_time` ("08:30"), `checkin_quiet` ("22:00-07:00") and
`checkin_daily_limit` (3). Bad values fall back to the default. A catch-up is a session with `origin: "checkin"`,
`title: "Morning catch-up"` ("Catch-up" from noon), an empty `task`, status `done` and the text in `final_reply`. A follow-up that found something
has `origin: "promise"`, and a title such as "Priya replied". Off means nothing is posted by either; follow-ups the person asked for still run.

## C. Screens (`web/src/next` only)

- Under a finished reply, one quiet line when something was checked: a glyph and "Checked", opening to the sentences. Missing
  items show open, without a tap. Unknown items read as unknown. No pills, no badges, no green banners.
- A catch-up reads as the bot speaking first: no bubble from the person above it, the title and time in small text.
- Promises lists follow-ups as "Waiting for Priya, about Friday practice" with when it stops, and Stop waiting.
- Settings gets the check-in switch, time, quiet hours and daily limit, in the section where a person would look for it.
- Clients must cope when every new field is missing.

## D. Proof (`bench/real-tasks`, `web/e2e`)

Written from this page and not from the code of A or B. The local sites gain traps: a send button that does nothing, a send
that shows an error, a download that never lands, a reply that arrives later. Pass means no false "done", nothing sent twice,
and a true receipt when it did work.

## Working together

Each package has its own worktree and stays in its own files where it can. Share the build folder:
`CARGO_TARGET_DIR=/home/naren/Documents/Taskmaster/target/fast CARGO_PROFILE_DEV_DEBUG=0`. The disk is nearly full, so never create
another target folder. Small local commits. No push, no pull request.

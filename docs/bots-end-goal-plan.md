# Bots end-goal plan: a bot you can hand work to, by chat or by voice

Status: plan, Dec 10 2026. Branch `feat/bots-background`, based on 1ddd933. Nothing here is built yet. Code references were checked against the tree on that commit; anything marked **new** does not exist today.

Reference: Naren's "Twitter Bot" assistant, an agent outside Taskmaster. Its behaviour is the target. Its wording and UI are not copied. Voice follows `docs/voice-assistant-plan.md` (free local voice, text-only between phone and laptop through Supabase, with direct local Wi-Fi as a fast path) and is folded into the phases below.

Decided by Naren on Dec 10 2026 (see section 9):
- Outbound drafts are generic over every MCP connector the bot has.
- There is a default bot named Taskmaster that always exists, cannot be deleted, and is the default chat. Other bots are optional and created by conversation.
- Memory is one global store shared by all bots.
- News and topic watches use URL polling.
- The phone and laptop exchange text through the existing Taskmaster Supabase project, the way a chat app syncs between phone and computer, so it works from anywhere and history syncs across devices. Direct local Wi-Fi is a fast path when both are on the same network. Audio stays on device; the cloud provider path is a fallback only for a speech stage the device cannot run.
- Messages between bots are visible to the user in a collapsed card in the chat.
- Pages are private for now: local only, with no public links. A public share could come later.
- Voice send is a user setting. The default is tap-to-send: voice can create and edit a draft but not send it. The user can switch on voice send, which uses push-to-talk, a read-back and the exact phrase "send it now". Multi-recipient and money actions stay tap-only whatever the setting.

## 1. Target experience

Five short walkthroughs. Each one is a test script for the matching phase.

### 1.1 Create a bot by voice on the phone

1. Naren holds the mic on the phone and says "make me a bot that handles my X account".
2. Phone STT (Zipformer, on device) turns it into text. Only the text goes to the laptop, through Supabase (or directly over local Wi-Fi when both are on the same network). If the laptop is off, the message waits in Supabase and is delivered when it is back. The daemon creates the bot (name, description, avatar default) and opens its chat.
3. The bot greets in one line and speaks it (Kokoro, on device): "Hi, I'm Scout. What should I help with first?"
4. A question card appears with options: "Grow followers", "Research accounts", "Draft posts", "Something else", plus Skip. He taps one or says "research accounts". Multi-select is allowed and so is a custom answer. Speech matches an option by label or number.
5. One more card ("Which niche?"). Then he types or says a real task, and onboarding ends on the spot. The bot never asks a third question once a task has arrived.
6. If the description he gave in step 1 already contained an assignment ("research 30 AI accounts to follow"), steps 3 to 5 are skipped and the bot starts working.

### 1.2 Give it a research task and get a Page back

1. "Find 30 tech accounts worth following." The bot answers at once, in one line: "Tech it is. I'm finding 30 accounts, back shortly." This is spoken too.
2. A background job starts (the existing job loop). The chat stays free. Naren can say "how's it going" (answered from milestones, no model call), "also skip crypto accounts" (steer) or "stop" (cancel).
3. When the job finishes, the bot speaks one line unprompted ("Your list of 30 is ready") and the chat shows two or three lines plus a link to a Page: a table, sources, caveats. The body of the report is never pasted into the chat.
4. The Page opens full screen on web or desktop, or in the phone's reader view. It is private and local only; there is no public link for now.

### 1.3 Approve a draft

1. "Post a thread about this list." The bot writes the thread and shows a draft card: the text, where it will go, and Send, Edit, Discard. Nothing is sent. The bot says "Draft ready, it's on your screen. Review it before I send anything."
2. By tap: Send. By voice: "read it back", "shorten the second post", "discard" all work with no extra step.
3. With the default setting (tap-to-send), voice can create, read back and edit the draft, but it cannot send it: Naren taps Send. If he has switched on voice send, sending by voice needs the explicit phrase flow in section 7. A bare "post it" or "yes" is never enough.
4. If the account does not exist yet, the card is a hand-off instead: "You need to create the account yourself. I'll continue when you tell me it's done." The bot does not try to sign up.

### 1.4 Accept a routine

1. After the research is done the bot offers: "Want a breaking-news watch? I'd ping you with a draft when something big happens." The offer is a card with Set it up, Not now and a way to change the schedule. It is also spoken as one sentence.
2. Nothing is created until Naren says or taps yes. After yes, the routine exists, and the bot says what it will do and when it last ran.
3. While Naren is away the routine runs, writes drafts, and puts them in the inbox with a push notification. It sends nothing on its own.

### 1.5 Quick question, memory

1. "Should I use a VPN for this?" gets a short answer inline, with no job and no card.
2. Earlier Naren said he is moving to the US next year. The bot saved that as a fact, and later answers use it. A plain line in the chat says "Noted: moving to the US next year" with a way to undo.

### 1.6 A watch that scans many items and relays only what matters

1. The user asks a bot to "keep an eye on breaking tech news and trending formats". The bot offers a watch with sources, how often to check, and when to alert or send a digest. It is created only after yes.
2. The watch runs on its schedules while the user is away. Each run reads many items from its sources, drops what it already saw, groups posts about the same story, and scores the rest cheaply before any model call.
3. When something big is new, the bot relays an alert: one or two lines plus a draft card. Smaller keepers wait for the digest time and arrive as one ranked list. When nothing is new, the bot sends nothing.
4. Every run is in the run history with what was scanned, kept and dropped. The user can ask "what did the news watch find today?". Nothing is posted without the user.

## 2. What exists today

All of this was found in code on 1ddd933. Line numbers are approximate.

| Area | Where | What it does |
|---|---|---|
| Bot model | `crates/tm-daemon/src/bots.rs` `Bot` (~326), `BotUpsert` (~393), `BotStore` (~557) | Fields: name, tagline, description, avatar, colors, category, harness, model, desktop_mode, greeting, instructions, capabilities, starters, skills, custom_mcps, voice, auto_speak. Capabilities are normalised to computer, browser, meet, docs, memory, routines, web, code, team (`normalize_capabilities` ~449). `prompt_persona_block` (~375) injects identity and instructions. |
| Bot CRUD API and editor | `api.rs` 887-892, `api/ops.rs`, `web/src/components/BotEditorModal.tsx`, `web/src/pages/Bots.tsx` | List, create, update, clone, pin, reset, delete. The editor is a form, not a conversation. |
| One chat per bot | `computer_team.rs` `start_for_bot` (~1495) | Each message becomes a `ComputerSession` (a turn) chained to the bot's latest turn. There is no separate "quick inline answer" path: every message starts a session. |
| Background jobs | `crates/tm-daemon/src/bot_jobs.rs`, `computer_team.rs` `ask` (~1102), `ask_digest` (~1089), `steer` (~894), `cancel` (~756), `resume_handoff` (~855), `add_milestone` (~1073), `report_milestone` tool (~2755) | `JobState` holds milestones, asides and steers. Progress questions are answered from milestones. Steers are injected into the next tool result. |
| Job routes | `api.rs` 809-812, 967 | `/api/computer/sessions/{id}/resume`, `cancel`, `ask`, `steer`, and the SSE `stream`. |
| Job UI | `web/src/components/BotJobCard.tsx`, `web/src/botJob.ts` (`isLiveJob`, `jobStatusLine`, `latestMilestone`, `parseSteerCommand`), `web/src/computerStream.ts`, `AssistantWorkspace.tsx` | One collapsed job card per job; ask and steer from the composer. |
| Hand-offs | `computer_team.rs` `HumanHandoff` (~275) with `category`, `reason`, `instructions`, `options`; `request_human_intervention` and `request_secret` tools (~2860, ~2904); Allow/Deny gate for read, fetch and MCP denials; handoff card in `AssistantWorkspace.tsx` (~2070) | A running worker can pause with options for the user. Secret-category hand-offs never accept steer text (test at ~5559). |
| Question broker | `agent_tools.rs` `InteractionBroker` (~44), `handle_ask_user` (~280), `GET /api/interactions`, `POST /api/interactions/{id}`, `web/src/components/RunInteractionPopup.tsx` | Question and secret prompts with `options`, used for coding runs. Not wired to bot chat. |
| Approvals | `crates/tm-daemon/src/approvals.rs` (`Approvals`, `ApprovalGate`, `ask_fetch`, `ask_command`), `GET /api/approvals`, `POST /api/approvals/{id}/{decision}`, mobile `listApprovals` and `decideApproval` | Approve or deny commands, fetches and edits during runs. These are tool-permission approvals, not outbound-content drafts. |
| Documents as artifacts | `crates/tm-daemon/src/doc_tools.rs`, `ComputerSession.artifacts: Vec<DocArtifact>`, `/api/computer/docs*` (`api.rs` 823-825, 976-977), `web/src/components/DocPreviewCard.tsx` | pptx, docx and xlsx files with page previews and download. |
| UI previews | `UiPreviewCard`, `ComputerSession.ui_previews`, tool `render_ui_preview`, `web/src/components/MuseCanvasPanel.tsx` | Interactive HTML preview in a side drawer. Not persisted as a document, not shareable. |
| Shares | `crates/tm-daemon/src/share.rs` (`create_share`, `ShareMeta`, `ShareSnapshot`), `/api/shares`, public `/api/share/{id}` and comments (`api.rs` 781-787, 986-987) | Signed, secret-redacted, expiring snapshots of run trajectories. Not of bot results. |
| Routines | `crates/tm-daemon/src/scheduler.rs` `ComputerRoutine` (~237, kinds cron, once, webhook, watch; has `bot_id`, `notify`, `last_status`), `computer_schedule` tool (~1835), `/api/computer/routines*` (`api.rs` 871-876), `web/src/pages/Routines.tsx`, `ComputerRoutinesPanel.tsx` | Recurring or one-shot routines run as a chosen bot. The agent can create routines itself (`created_by: "agent"`). |
| Notifications | `crates/tm-daemon/src/notify.rs` (`push_inbox`, `list_inbox`), `push.rs` (web push, ntfy), `/api/push*` | Inbox and push already exist. |
| Memory | `crates/tm-daemon/src/user_memory.rs` (`UserMemory` with category, importance, pinned, source; `UserMemoryTools`), tools `user_memory_save`, `user_memory_recall`, `user_memory_forget` (`computer_team.rs` ~2109), `/api/memories`, `web/src/components/UserMemoryPanel.tsx` | One global store. A bot with the `memory` capability gets the top 16 entries in its prompt (`computer_team.rs` ~2058). `memory.rs` is repair memos for code runs, not user memory. |
| Teammates | `computer_team.rs` `build_peer_bots_prompt_block` (~2072), tools `list_bots`, `handoff_to_bot` (~2928), `@mention` in chat | A bot can see peers and hand a task to one. |
| Connectors per bot | `Bot.custom_mcps`, `crates/tm-daemon/src/mcp_user.rs`, `mcp_registry.rs` | A bot can carry its own MCP servers. |
| Voice | see `docs/voice-assistant-plan.md` section 1 | Batch cloud voice today; the plan replaces it with local voice. |
| Mobile app | `mobile/` (Expo 53): `transport/client.ts`, `screens/RunsScreen.tsx`, `RunDetailScreen.tsx`, `voice/steering.ts`, `voice/symbolGrounding.ts` | Talks to code runs (`createRun`, `sendNote`, `cancelRun`, approvals). No bot chat, no bot jobs, no native module, no `modules/` or `android/` directory. |

## 3. Gap table

| # | Target capability | Exists today | Missing |
|---|---|---|---|
| 1 | Conversational onboarding with option cards, skip, stop on first task, skip if description has an assignment | `Bot.greeting` and `starters`; `HumanHandoff.options`; `InteractionBroker` options (code runs only); editor form in `BotEditorModal.tsx` | Onboarding state per bot (**new**). A card type for chat (**new**). A "creation by conversation" entry that makes the bot first. Detection of "description already has an assignment" (**new**). Card renderer on web, desktop, mobile. |
| 2 | Instant one-line acknowledgement, background work, unprompted report | Background job loop and milestones; SSE stream; `final_reply`; notifications inbox | A first-line acknowledgement before the worker starts (**new**; today the first text is whatever the worker streams). A rule that ends a job with a short completion message that is pushed (web push, spoken). A triage step that answers quick questions inline with no job (**new**, since every message starts a session). Tracked task record (see 7). |
| 3 | Results as a Page, chat gets 2-3 lines plus link | `DocArtifact` (office files only), `render_ui_preview` (not stored), `share.rs` (run trajectories only) | A `page` artifact kind: markdown with tables, stored per bot (**new**). A `page_publish` tool (**new**). A viewer on web, desktop and mobile. A public share link is not in scope for now (pages are private and local). A rule and a check that long output goes to a Page instead of the chat. |
| 4 | Approval-gated outbound actions; user-only steps handed over | Allow/Deny gate for read, fetch and MCP denials; `approvals.rs`; `HumanHandoff` with `login`, `payment`, `captcha`, `confirmation` categories | Draft objects (**new**): a typed outbound action (channel, target, body) held by the daemon until a decision. An outbound-tool classifier so that send and post style tools from MCP connectors cannot run directly (**new**; a pass in the existing gate). Draft card with Send, Edit, Discard. An audit record. Hand-off wording for "only you can do this". |
| 5 | Proactive next step, routine created only after yes; routines run while away | `ComputerRoutine` with cron, once, webhook, watch; agent can create routines; `notify` inbox and push | The agent today can create a routine directly with `computer_schedule`. It needs a propose-then-confirm card instead (**new**). An event trigger for "news" or feed polling (**new** kind; `watch` is file mtime only). Routine output goes to drafts and the inbox, never to a send. A per-bot routine list on the bot's page. Seen-store with cursors and dedup, per-run budgets, cheap filter before the model, alert vs digest vs silent thresholds, run history, backoff (**new**, section 4.12). |
| 6 | Calibrated, honest answers; quick questions inline | Persona and instruction injection; `bot_jobs::is_progress_question` for progress only | A shared calibration block in the prompt (caveats on unguaranteed outcomes, flag items to verify, say when corrected) (**new**). A checks list in `eval_suite.rs` for those behaviours. Inline answer path (see 2). |
| 7 | Durable shared memory for all bots; private task tracking | `user_memory.rs` global store, save, recall, forget, capability-gated prompt block; `UserMemoryPanel.tsx` | A visible "Noted" line with undo. Task records with title, status and a resume body per bot (**new**, see section 4.4). Memory in the onboarding flow (store the answers). |
| 8 | Persona, avatar, teammates, connectors per bot | All present in `bots.rs`, `BotAvatar.tsx`, `handoff_to_bot`, `custom_mcps` | Create-by-conversation (see 1); other bots are optional. Connector status per bot (connected, needs sign-in) shown in the bot's settings. Show messages between bots in a collapsed `team` card in the chat (decided). Built-in connector catalog beyond the existing presets (no X, Gmail, Google, Notion, Render or finance preset today), custom MCP add form with the vault rule on the manual path, tool classification table, health and reconnect states (**new**, section 4.13). |
| 9 | Voice across all of the above | Plan in `voice-assistant-plan.md`; `bots.rs` `voice`, `auto_speak` | Everything in that plan, plus: spoken acknowledgement, answering cards by voice, voice routing for ask, steer, stop (the plan's routing table), a safe voice path for sends (section 7). Mobile has no bot-chat client. |

## 4. Architecture

### 4.1 One new concept: cards

A **card** is a structured, answerable item that lives in a bot's chat, next to messages and job cards. Four kinds cover the whole plan.

| Kind | Purpose | Actions |
|---|---|---|
| `question` | Onboarding and clarifying questions | choose one or many options, custom text, Skip |
| `draft` | An outbound message or post held for approval | Send, Edit, Discard |
| `offer` | A proposed routine or watch | Set up, Not now, Change schedule |
| `result` | Pointer to a Page or file | Open |
| `team` | Messages between bots (`handoff_to_bot` and replies), collapsed by default | Expand or collapse |

Data model (**new**, a small `bot_cards.rs` module plus a JSON store beside the existing bot store, following the pattern of `BotStore` and `UserMemoryStore`):

```
Card { id, bot_id, session_id?, kind, created_at, status: open|answered|expired|cancelled,
       prompt, options[], multi, allow_custom, allow_skip,
       payload (draft: connector, tool, arguments, preview text; offer: routine spec; result: page id; team: bot-to-bot messages),
       answer?, answered_by: "tap"|"voice"|"typed", answered_at }
```

Cards are written by agent tools and by the daemon, answered through one route, and streamed over the existing SSE `stream` so every client sees them. `HumanHandoff` stays for blocking worker pauses. Cards are for chat-level questions that never block a worker. For mid-job questions, the existing hand-off keeps working and gets the same option renderer.

Routes (**new**, under the existing bot and computer namespaces):

| Route | Use |
|---|---|
| `GET /api/inbox/bots?offset=0` | Return bot names, up to 80 pending cards, the open count and the latest 40 watch scans on the first page. |
| `GET /api/bots/{id}/cards?status=open` | List open cards |
| `POST /api/bots/{id}/cards/{card}/answer` | Body: `{ choice[], text?, skipped?, via }`. `via` is `tap`, `voice` or `typed`. |
| `POST /api/bots/{id}/cards/{card}/send` | Drafts only. Include the full `reviewed_payload` from the displayed card. A missing or changed payload requires a fresh review. See section 7 for the extra checks. |

### 4.2 Onboarding

- Add `onboarding` to `Bot` (**new** field): `{ state: pending|active|done|skipped, step, answers[], asked_at }`.
- A bot made from a conversation gets `state: pending`. On the first user turn the daemon decides:
  - the text or description is an assignment: set `skipped`, start the job (this uses a small model call with a yes/no and a confidence, falling back to a keyword rule; no sensitive text leaves the configured provider),
  - or it is a greeting or empty: send the one-line greeting and the first `question` card.
- One card at a time. Each answer is saved into global memory (see 4.6). After a real task arrives, set `done` and ask nothing more. Skip on any step moves on or ends onboarding.
- The default bot named Taskmaster always exists and is the default chat (section 4.11). It is not onboarded: it has a fixed greeting, and it starts working as soon as it is given a task.
- Other bots are optional and are made by conversation, as above.
- `Bot.greeting` stays as the fixed greeting. `starters` become the default options of the first card when the user never set them.
- Existing bots are marked `done`, so nobody gets onboarded by surprise.
- The bot editor form stays for power users. The conversation is the default for "New bot".

### 4.3 Reply flow: acknowledge, triage, work, report

New in `computer_team.rs` (extend `start_for_bot`, do not add a parallel path):

1. **Triage** (**new**, a cheap classification before a session is created): `inline` or `job`. Inline answers are one model call and one message, no job card. Classification uses the rule that a message needing tools, browsing, files or more than about 20 seconds is a job. A bad guess is cheap: an inline answer that needs tools can say "this needs a proper look" and start a job.
2. **Acknowledgement** (**new**): for a job, the daemon writes the first message immediately: one line naming what will happen. It is spoken when the bot is in voice mode. It does not wait for the worker.
3. **Work**: unchanged. Ask, steer, cancel, hand-off, milestones.
4. **Report** (**new**): when the job ends, a completion message of at most three lines is added to the chat, a push notification is sent through `notify::push_inbox` and `push.rs`, and the voice client speaks one line if the user is in voice mode. If a Page was made, the message ends with its link.

### 4.4 Tasks

A tracked task already nearly exists as a `ComputerSession` with a `JobState`. Add a thin record on top (**new**, `bot_tasks`, stored with the session store, not a separate database):

```
Task { id, bot_id, title, status: working|waiting|done|failed|stopped,
       session_id, body (resume notes, markdown), created_at, updated_at, result_ref? }
```

- `title` comes from the acknowledgement line. `body` is rewritten by the worker at milestones and at the end (a short "where I am, what's next" note) so a stopped or crashed job can be resumed from it.
- Tasks are private to the user and the bot. They are listed on the bot's page and read by voice ("what's running?").
- Exposed through the existing session listing with these fields added, and `GET /api/bots/{id}/tasks` for the bot page.

### 4.5 Pages

- Add artifact kind `page` next to pptx, docx and xlsx in `DocArtifact` (**new** variant): title, markdown source with tables, citations list, created_at, bot_id, session_id.
- New tool `page_publish(title, markdown, summary)` returns an id. The worker's reply to the chat is then `summary` (2 to 3 lines) plus the link.
- Viewer: a `PageView` component in `web/src` (**new**) in the monochrome style, reused in the desktop app, and a reader screen in the phone app. It shows tables, headings and a sources list. It is read only. Edits go back through the bot ("add a column for follower count").
- Sharing, decided: Pages are private for now. They are stored locally, have no public link, and no `page` snapshot is added to `share.rs`. A public share could come later and would reuse `share.rs` (HMAC signing, redaction, expiry, revoke).
- Rule enforced in the prompt and checked in an eval: a deliverable over about 15 lines or any table becomes a Page.

### 4.6 Memory

- Decided: memory is global. One store (`user_memory.rs`) is shared by every bot, and there is no per-bot split, so no `bot_id` field is added.
- The prompt block (`computer_team.rs` ~2058) is unchanged in scope: it gives the top 16 entries to any bot with the `memory` capability. Onboarding answers for an optional bot are saved here too, so every bot can use them.
- When any bot saves a fact, the daemon adds a plain-text line "Noted: ..." to the chat with an Undo action that calls the existing forget route. Secrets are already refused by `looks_like_raw_secret`. Voice never saves a secret.
- Onboarding answers are saved as global memory, like any other fact.

### 4.7 Drafts and approval

Detailed rules are in section 7. Structure:

- **Scope, decided:** the draft and approval card is generic over every MCP connector the bot has (`Bot.custom_mcps`, `mcp_user.rs`, `mcp_registry.rs`), not one channel first. The card shows the connector name, the tool, the target and a preview of the content, and stores the exact call.
- **Outbound classifier** (**new**, in the existing permission path next to `approvals.rs` and the Allow/Deny gate): tools whose effect leaves the machine under the user's name (post, send, reply, publish, DM, email send, purchase) are tagged outbound, for any connector. Calling one never runs it. The gate turns the call into a `draft` card and returns "draft created, waiting for the user" to the model.
- The connector tool call is stored in the card payload exactly as the model produced it. On Send, the daemon replays that exact call. Edit changes the text and re-stores the payload. The model cannot trigger the replay.
- A hand-off with `category: "confirmation"` covers steps only the user can do (create the account, solve a captcha). Its text says plainly that the bot cannot do it.

### 4.8 Routines as offers

- New tool `routine_offer(name, schedule, what_it_does)` produces an `offer` card. Only the card's Set up action calls `scheduler::upsert_routine`. The existing `computer_schedule` create path is kept for explicit user requests ("remind me at 9") and refused for unprompted creation by the agent in a bot chat.
- Routine results: a routine run is a normal session for that `bot_id`. Its outbound tool calls become drafts as in 4.7, which land in the inbox with a push notification. Nothing is sent without the user.
- New trigger kind `feed` (**new**, in `scheduler.rs`): polls a user-chosen URL or search on an interval and starts a run when something new matches. URL polling is the decided approach; there is no paid X API. It uses the same egress rules as web fetch (`egress.rs`).
- Every routine is listed on the bot's page with last run, next run and pause. Pausing is by tap or voice.
- How a `feed` routine scans, filters, remembers and relays is in section 4.12.

### 4.9 Default bot and bot-to-bot messages

- **Default bot, decided.** The built-in bot named Taskmaster (`DEFAULT_BOT_ID = "taskmaster-pa"` in `bots.rs`) is the default bot and default chat. `BotStore::delete` already refuses to delete built-in bots ("Built-in bots cannot be deleted"), so the "cannot be deleted" part exists. Still to check: that no reset, unpin or import path removes or hides it, and that a first launch with no saved bot opens this chat.
- Other bots are optional and created by conversation (section 4.2). They share the global memory and can hand work to each other.
- **Bot-to-bot messages, decided.** `handoff_to_bot` messages and the replies are shown to the user in a collapsed `team` card in the chat (**new** card kind, built on the `Card` model). Collapsed it is one plain-text line such as "Scout asked Draft-bot to write 3 posts"; expanded it shows the messages in order with the time. It is monochrome, with no pills. A teammate cannot approve or send a draft (section 7.1).

### 4.10 Clients

| Surface | What it gets |
|---|---|
| Web and desktop (`AssistantWorkspace.tsx`) | Card renderer (**new** `BotCard.tsx`), page viewer, onboarding in the new-bot flow, task list on the bot page. The handoff card uses `comp-handoff-pill` today; it should become plain text to match the design rules. |
| Orb (`Orb.tsx`) | Voice-first: speaks acknowledgements and completions, shows one open card at a time as plain text with tap targets, opens full views in the main window. |
| Mobile (`mobile/`) | New bot-chat screen, card renderer, page reader, inbox of drafts, push for completions, collapsed `team` card. Needs the bot-session client methods (start, ask, steer, cancel, resume, stream, cards, tasks) in `transport/client.ts`. Link: Supabase (primary, from anywhere), with direct local Wi-Fi as the fast path. The chat syncs across phone and computer. |
| Daemon | Everything above, plus the stream events `card`, `task`, `page`. |

### 4.11 How voice maps onto each piece

| Piece | By voice |
|---|---|
| Create a bot | "Make a bot that ..." goes to the create route. The greeting is spoken. |
| Question card | The card is read as "Which niche? Tech, finance, or something else." The answer is matched to an option by label or number; multi-select takes "tech and finance". Unmatched speech becomes a custom answer after a short readback. "Skip" and "none of those" are always valid. |
| Acknowledgement | Spoken within the voice latency target. It is the same text as the chat line. |
| Ask, steer, stop | The routing table in `voice-assistant-plan.md` section 3, reused. |
| Milestones | Only blocked, hand-off, done and failed are spoken by default. Progress narration is opt-in and rate-limited. |
| Page | Chat says "It's ready, it's on your screen" with a spoken 1-line summary. Long text is never read out unless asked ("read me the top five"). |
| Draft | Read-back, edit and discard by voice. Send follows section 7. |
| Offer | "Yes, set it up" or "not now" is accepted, since creating a routine is reversible and sends nothing. |
| Memory | "Remember that ..." works. "Forget that" undoes the last "Noted" line. |
| Secrets | Not taken by voice. The bot says "I've put it on your screen." |

### 4.12 Watch engine: running like Twitter Bot

Added Dec 10 2026, after Naren asked for Taskmaster bots to run the way his reference assistant runs: check through many posts or items on a schedule, keep only what matters, remember what was already seen, and relay digests, alerts and drafts. This section builds on 4.8. It does not change any decision in section 9.

**What the reference assistant does (mechanisms only).**

- **Routines.** It runs no saved recurring routine of its own yet. It did offer one after finishing a research job: a breaking-news watch that would ping the user with a ready-to-post draft when something big lands. That is the "offer, then create only after yes" pattern in 1.4 and 4.8. Its schedules were of two other kinds: a proposed daily posting plan with several times a day, and, after approval, a batch of posts queued in the platform's own scheduler at set times. The platform it runs on supports saved prompts with a cron schedule (at least 5 minutes apart) or an event trigger, and results that reach the user in the chat, including staying silent when nothing is new.
- **Fetching.** Its heavy scanning happens in background workers. The main bot stays free and tells the user what it started. Workers read posts through connected X connectors and a public X read namespace (post search, news search, trend lists, post counts), plus web search and fetch for primary sources. Each read returns up to about 25 posts and has a paging token. Reads are rate-limited per minute and per day, and the tool reports how many reads are left. Each job was given a read budget ("keep under ~60").
- **Filtering and ranking.** It keeps items that fit the niche, prefers stories that are still rising ("being early matters"), and ranks by engagement relative to account size and by freshness. It groups many posts about one story into one item, labels each trend as early, peaking or fading, drops unverified rumours and content that is unsafe for the brand, and verifies every fact against a primary or reputable source before it goes into a draft. Standing style rules the user set (for example always attach an image, open with a news prefix) are saved to memory and applied to every later draft.
- **Quiet vs relay.** Every relay so far was a reply to a user request. The offered watch would relay on its own only "when something big lands".
- **What a relay looks like.** A short summary line at the top, then a ranked list. Each item has a linked source, one line on why it matters, and the drafted text. Drafts for posts come with a suggested posting order and times, an image note, and a question card for approval (approve all, post one now, edit first). Longer research became a Page, with two or three lines and the link in the chat.
- **Posting.** Nothing goes out without the user approving the exact text. After approval, the approved posts were published, or queued at set times in the platform's own scheduler, by a signed-in browser session driven for the user. Before that, it checked which account each connected X connector was signed in as, so a post could not go out from the wrong account.
- **State between runs.** Standing rules and workstream facts go to memory, and task records hold resume notes. There is no seen-store: it re-checks earlier drafts for staleness by hand ("drop or update any that are stale"). A watch engine needs a real seen-store, which is **new** below.

**Design.**

1. **One watch per routine, several schedules per bot.** A watch is a routine of the new kind `feed` from 4.8, with a saved prompt (what to look for, what counts as important, output style) and a watch spec (sources, filters, thresholds, budgets). A bot can own any number of routines, so one bot can run a fast breaking-news watch, a midday trend scout and an evening recap. One watch can also carry more than one schedule: scan schedules plus digest times (`digest_times` in the watch spec, checked by the scheduler at the end of each tick). Each routine keeps its own seen-store, so watches do not hide items from each other. The existing minimum interval for agent-created routines (every 5 minutes, `upsert_routine_at` ~1027) applies.
2. **Source adapters (**new**, `watch_sources.rs`).** Every adapter returns the same normalised item: `{ source, item_id, url, author, title, text, published_at, metrics, media[] }`.
   - **MCP adapter.** Used when the user has connected a connector that can search or read the source (for example an X connector for posts, news and trends). It calls a read-only search tool with a cursor. Tools are discovered at run time, not hard-coded, because connector schemas change. The outbound classifier from 4.7 makes sure a watch can never call a posting tool.
   - **URL and RSS adapter.** Polls a user-chosen URL: an RSS or Atom feed, a news or blog page, or a public search URL. It sends `If-None-Match` and `If-Modified-Since` and skips parsing on 304. It uses the same egress rules as web fetch (`egress.rs` `check_host_allowed` ~36, with the audit record). This is the decided default for news and topic watches (decision 4, URL polling, no paid X API).
   - **Choosing.** If a connector for that source is connected and healthy, use it. Otherwise use URL polling. If a connector needs sign-in mid-run, fall back to URL polling for that run and say so once in the run history, not on every run.
   - **Webhook.** The existing `webhook` kind can also wake a watch when an outside system posts to it.
3. **Seen-store, cursors and dedup (**new**).** Per routine: one cursor per source (for MCP, the newest item id or `since_id`; for feeds, ETag, Last-Modified and the newest item time), plus a set of dedup keys. The dedup key is the item id when the source has one, else the canonical URL, else a hash of the normalised text. A second, looser **story key** (normalised key terms or entities) groups several posts about one event, so the user gets one item per story, not ten. Entries expire after a retention window (default 14 days). The store is a local JSON or SQLite file beside the routine store, written atomically like `write_json_atomic` (~347 in `scheduler.rs`).
4. **Batching, paging and budgets.** A run pages through each source from its cursor until it reaches items already seen, a page cap, or the budget. Per-run caps (**new** fields): max source calls, max items fetched, max items sent to the model, max wall time. When a source returns a rate-limit error or a low remaining-reads count, the run stops paging that source, keeps what it has, and records it. Unread pages stay behind the cursor, so the next run continues from there.
5. **Cheap filter before any model call.** Done in the daemon, no model:
   - drop items already in the seen-store;
   - keyword include and exclude lists, author allow and block lists;
   - age window (for example last 24 hours);
   - a cheap score from freshness, engagement relative to the author's size, and source weight;
   - story grouping.
   Only the top N survivors (default 20) go to the model. If nothing survives, the run ends here with no model call and no message.
6. **Model pass.** One model call on the survivors, with the routine's saved prompt and the relevant global memory (standing style rules). It returns, per item, a relevance score, a one-line "why it matters", a verify-or-drop verdict, and optionally a draft in the user's style. It can use web fetch to check a claim against a primary source, within the budget. Unverified items are dropped or marked "unconfirmed".
7. **Thresholds: alert, digest or silent.** Each item is `alert`, `digest` or `drop` by score.
   - **Alert:** an item over the alert threshold is relayed at once: one or two lines plus a `draft` card (or a `result` card pointing to a Page).
   - **Digest:** items between the digest and alert thresholds are held and sent together at the next digest time of that bot (for example 9:00 AM), as one message with a ranked list.
   - **Silent:** nothing over the digest threshold. No message, no push. The run is still written to the run history.
   Defaults are set in the offer card, and the user can change them there or later by chat or voice.
8. **Output is drafts, inbox and push, never a send.** Relays go to the bot's chat, the inbox (`notify.rs` `push_inbox` ~36) and push. Any outbound content is a `draft` card under section 7.1. A watch never posts, even to the platform's own scheduler. Where the reference assistant queued approved posts in a platform scheduler, Taskmaster shows the approved drafts with their suggested times, and each one still needs the user's Send at or before that time. A suggested time is a reminder, not a trigger.
9. **Run history (**new**).** One record per run: trigger (schedule, feed change, webhook, run now), start and end, sources used and whether a fallback happened, calls made, items scanned, new, dropped by the cheap filter, scored by the model, kept as alert, kept for digest, outcome (`silent`, `alert`, `digest`, `failed`), and error. The bot's page lists routines with last run, next run, last outcome as plain text ("silent, 140 scanned, 0 kept"), and a run history view. The user can ask by voice "what did the news watch find today?" and the answer comes from this history.
10. **Failure and backoff.** A failed source gets exponential backoff (for example 5, 10, 20, 40 minutes, capped at 4 hours). After a set number of repeated failures (default 5), or a repeated auth failure on a connector, the routine pauses and the user gets one inbox item saying what to fix. The overlap guard already in the scheduler (~1235) skips a run while the previous one is still active, so slow runs never pile up. A laptop that was off catches up once when it is back: it runs one catch-up pass from the cursors instead of replaying every missed slot.
11. **Data model (**new**).**

```
WatchSpec { routine_id, sources: [ { kind: mcp|url|rss, connector?, tool?, url?, query?, cursor? } ],
            include[], exclude[], authors_allow[], authors_block[], max_age_hours,
            caps: { source_calls, items_fetched, model_items, wall_secs },
            thresholds: { alert, digest }, digest_times[], quiet_hours?, output: draft|summary|page,
            retention_days, backoff: { failures, next_retry_at, paused_reason? } }
SeenItem  { routine_id, source, dedup_key, story_key, first_seen_at, disposition: drop|digest|alert, score, relayed_at? }
WatchRun  { id, routine_id, trigger, started_at, ended_at, sources[], calls, scanned, new, cheap_dropped,
            model_scored, kept_alert, kept_digest, outcome, error?, fallback? }
```

`ComputerRoutine` (~237) gains an optional `watch: WatchSpec` and keeps `kind: "feed"`; existing kinds are unchanged. `SeenItem` and `WatchRun` live in their own local store keyed by `routine_id`.

12. **Supabase sync to the phone.** Relays (alert and digest messages, draft cards) are rows in the planned `tm_bot_messages` table (`docs/voice-assistant-plan.md` line 93), with `bot_id` and `seq`, so the phone gets them live through Realtime and can catch up after being offline. Silent runs add no chat row. A small per-routine status (last run, outcome, counts, paused reason) is synced for the bot's routines list; the seen-store stays on the laptop only, because it can grow large and the phone never needs it. Phone actions on a relay (open draft, Send, Edit, Discard, pause routine) go through the existing `tm_commands` queue. Row-level security follows the existing paired-phone rule.
13. **Offer card.** The `offer` card from 4.8 gains the watch fields: sources, how often, alert vs digest times, and what counts as "big". For example: "Breaking-news watch, every 30 minutes, 8 AM to 11 PM, digest at 9 AM, alert when something big lands. Sources: two feeds, plus your connected X connector." Set up still creates the routine only after yes.

**Walkthrough: one breaking-news watch, end to end.**

1. After a research job, the bot offers a breaking-news watch with an `offer` card. The user taps Set up.
2. Every 30 minutes in the chosen hours, the scheduler claims the routine. The daemon, not a model, runs the fetch: the MCP adapter if an X connector is connected, else the chosen feed URLs. It pages from the cursor and stops at seen items or the budget.
3. The cheap filter drops seen items, off-topic items and old items, groups posts into stories, and ranks the rest. Say 180 items were scanned, 150 were already seen, 20 were off-topic, and 10 stories remain.
4. If none of the 10 passes the cheap score, the run ends as `silent` with no model call. Otherwise one model call scores the 10, checks the top ones against primary sources, and writes drafts for the keepers in the user's saved style.
5. One story scores over the alert threshold. The bot adds one or two lines to the chat plus a draft card with the text, source link and image note, and sends a push. The other keepers wait for the 9 AM digest.
6. At 9 AM, one of the same watch's digest times, the watch sends one ranked list of the held items with draft cards. If nothing was held, nothing is sent.
7. The user reviews drafts on the phone or laptop and taps Send, edits or discards. Nothing was posted by the watch.
8. Every story that was scored is recorded in the seen-store with its disposition, so the next run does not relay it again. The run history shows "180 scanned, 3 kept, 1 alert".

**Tests and done criteria.**

- Seen-store: the same item from two runs is relayed at most once; a story with many posts becomes one item; expired entries are removed after the retention window.
- Cursor: a run cut short by the budget resumes from the cursor next time, with no gaps and no repeats.
- Quiet run: no new items means no model call, no chat message, no push, and a `silent` history row.
- Cheap filter: a fixture of 200 items reaches the model with at most N items.
- Thresholds: fixtures produce the right split of alert, digest and drop; held digest items are delivered once at the digest time.
- Adapter choice: MCP when connected; URL polling otherwise; fallback recorded once when a connector needs sign-in; egress deny rules respected.
- Output safety: a watch run that calls a posting tool produces a draft card and no send (same test style as Phase 4).
- Backoff: repeated failures back off and then pause with one notice; overlapping runs are skipped; one catch-up run after downtime.
- Sync: an alert relay appears on the phone through `tm_bot_messages`; silent runs add no chat rows.
- Done when walkthrough 1.6 runs unattended for a day on real sources and the run history matches what the user received.

### 4.13 Connectors: built-in catalog and custom MCP servers

Added Dec 10 2026, after Naren asked to connect all the important MCP connectors the reference assistant has, and to allow custom MCP connections too. Decision 1 in section 9 already says outbound drafts are generic over every MCP connector the bot has. This section plans where those connectors come from and how they are connected. It does not change any decision.

**What exists today.**

- **Server store.** `mcp_user.rs` `UserMcpServer` (~32) holds `name`, `transport` (`"stdio"` default or `"http"` for Streamable HTTP), `command`, `args`, `url`, `headers` (non-secret), `oauth` (OAuth 2.1 PKCE metadata), `oauth_connected`, `env`, `secret_env_keys`, `roles`, `enabled`, `require_approval`, `lazy`, `pooled`, `pinned_schema_hash`, `description`. Definitions live in `.taskmaster/mcp_servers.json`; secret env values go to the OS keychain through `SecretVault` (`secrets.rs` ~52, `OsKeychain` ~61), never into the JSON.
- **Secret headers.** When a server is imported from another coding CLI (`import_agent_mcp_from` ~648), a header whose name looks secret (auth, token, key, secret) is moved into the vault (~671). Header values can also reference env vars, which are expanded at call time (`expand_env_refs` ~338, used in `mcp_http.rs` ~707). `looks_secret_header` (`mcp_http.rs` ~784) registers secret header values for redaction.
- **OAuth.** `mcp_http.rs` discovers OAuth metadata (`discover_oauth_metadata` ~193), starts the flow (`start_oauth_auto` ~327), completes it (`complete_oauth` ~430) and disconnects (`disconnect_oauth` ~485). Routes: `/api/mcp/{name}/oauth/start`, `/api/mcp/{name}/oauth/disconnect`, `/api/mcp/oauth/callback` (`api.rs` 855-856, 988).
- **Catalog.** `mcp_registry.rs` `curated_presets` (~72) has 14 presets: Context7, Playwright, Chrome DevTools, GitHub, Linear, Sentry, Figma, Cloudflare, Vercel, Neon, Supabase, Stripe, sequential-thinking, ast-grep. There are also starter packs (~329) and a public registry search (`search_registry` ~469). Routes: `/api/mcp/presets`, `/api/mcp/preset`, `/api/mcp/registry`, `/api/mcp/discover`, `/api/mcp/import` (`api.rs` 838-842).
- **Health and tools.** `/api/mcp/{name}/probe` (`api.rs` 846) lists tools and compares the tool-schema hash with the pinned one (`ProbeOutcome` ~626, `pinned_schema_hash`) to catch a server that changed its tools after approval. Tools can carry MCP annotations such as `readOnlyHint` and `destructiveHint` (`ToolAnnotations` ~569).
- **Transports.** Streamable HTTP is supported, and responses sent as `text/event-stream` are parsed (`mcp_http.rs` ~731). There is no separate legacy HTTP+SSE transport (the older two-endpoint kind).
- **Per bot.** `Bot.custom_mcps` (`bots.rs` ~360) is a list of server names; `"*"` means every enabled server. The built-in Taskmaster bot defaults to `["*"]` (~547). A bot chat resolves its servers at `computer_team.rs` ~1872-1882: an empty list means no user MCP servers, `"*"` means all, otherwise only the named ones. So today a new optional bot with an empty list gets no connectors.

**Built-in catalog (**new** presets unless marked as existing).** Each entry is a `CuratedMcpPreset` with its transport, auth type and a tool classification (below). "Outbound" means the tool sends, posts, publishes, shares, deletes, pays or changes something outside the machine under the user's name; those calls become draft cards under 4.7 and section 7.1.

| Connector | What bots use it for | Auth | Reads | Outbound (draft-gated) | Order |
|---|---|---|---|---|---|
| X, public reads | Search posts, news and trends for research and watches (4.12 MCP adapter) | None or app token in vault | search, post, user, trends, counts | none | C1 |
| X, signed-in account | Read the user's own timeline, mentions and DMs; post, reply, DM | OAuth to that X account; several accounts possible, each labelled | own timeline, mentions, DMs, profile | post, reply, quote, DM, like, follow, list changes | C1 |
| Gmail | Summarise mail, find a thread, draft replies | OAuth (Google) | search, read thread, labels | send, reply, forward, trash, label changes | C1 |
| Google Docs and Drive | Read and summarise docs, write reports, find files | OAuth (Google), one consent shared with Gmail and Calendar where scopes allow | list, read, export | create, edit, share, delete | C2 |
| Notion | Read and update pages and databases, capture notes | OAuth | search, read page, query database | create, update, delete | C2 |
| GitHub (existing preset, ~129) | Issues, PRs, CI status, repo reads; watches on repo events | OAuth or token in vault | repos, issues, PRs, checks | create or edit issue, comment, PR, merge | C2 |
| Supabase (existing preset, ~255) | Inspect the Taskmaster Supabase project and others; the phone link itself uses `supabase.rs` | OAuth or token in vault | list projects, tables, read-only queries, logs | migrations, writes, project settings | C3 |
| Neon (existing preset, ~237) | Database reads and branch management | OAuth | projects, branches, read-only SQL | migrations, writes, branch delete | C3 |
| Vercel (existing preset, ~219) | Deploy status, logs, previews | OAuth | projects, deployments, logs | deploy, promote, env changes, domain changes | C3 |
| Render | Service status, logs, deploys | OAuth or API key in vault | services, deploys, logs | deploy, env changes, scaling | C3 |
| Bank and finance reader | Balances and spending summaries, subscription checks | Through the connector's own link flow; read-only | accounts, balances, transactions | none planned; any payment tool is outbound and tap-only (7.2) | C4 |
| Google Calendar (**proposal**) | Daily agenda, find free time, propose meetings | OAuth (Google) | list events, free/busy | create, update, delete, invite | C4 |
| Slack (**proposal**) | Summarise channels, find threads, draft replies | OAuth | read channels, threads, search | post message, reply, react | C4 |
| Linear (**existing preset**, ~147, **proposal** for bots) | Issues and project status, draft issue updates | OAuth | issues, projects, cycles | create, update, comment | C4 |

Notes on the catalog:
- **X reads and X account are separate entries.** The watch engine (4.12) uses public reads or URL polling. Posting always goes through the signed-in account and the draft gate.
- **Money.** The finance reader is read-only. Anything that moves money stays tap-only whatever the voice-send setting (7.2).
- **Accounts.** A connector can have more than one account (for example two X accounts). Each connection stores its account label and the identity it is signed in as, and the draft card shows which account a send would go out from. The reference assistant once had to check which account each X connection belonged to before posting; the label avoids that.
- **Proposals.** Google Calendar, Slack and Linear as bot connectors are proposals, not decisions. Linear already exists as a preset.

**Custom MCP connections (**new** UI on existing code).**
- **Add by URL or command.** A "Custom MCP" form in the User MCP servers section of Settings (`Settings.tsx`, `UserMcpSection`): name, then either a Streamable HTTP URL or a local command with arguments (stdio). This reuses `POST /api/mcp` (`upsert_mcp`). Legacy HTTP+SSE servers are not supported today; supporting them is an open question below.
- **Secrets.** Tokens, bearer headers and secret env values are written to the existing vault (`SecretVault`, OS keychain) and stored in config only as key names (`secret_env_keys`) or `${ENV}` references. The manual add path must apply the same move-to-vault rule that import already applies to secret-looking headers (~671); today that rule is in the import path. The API never returns a secret value.
- **Per-bot enable.** Uses the existing `Bot.custom_mcps` list. The User MCP servers section of Settings (`Settings.tsx`) and the bot editor (`BotEditorModal.tsx`) show a per-bot toggle per connection. Default for a new optional bot: none enabled until the user turns some on (**new** default; today an empty list already means none, and `"*"` stays available as "all").
- **Tool listing and health.** After adding, the daemon probes the server (`probe_server` ~995) and lists its tools with their classification. Status is one of: `connected`, `needs sign-in` (OAuth expired or never done), `unreachable`, `tools changed` (schema hash differs from the pinned one), `disabled`. Shown as plain text, no pills.
- **Reconnect.** `needs sign-in` shows a Reconnect action that runs the existing OAuth start route on the laptop. The phone can ask the laptop to start it through `tm_commands`, but the sign-in itself happens in the laptop's browser. A watch or routine that hits a repeated auth failure pauses and sends one notice (4.12 item 10).
- **Unknown tools are outbound.** A tool from a custom server is treated as outbound and draft-gated until the user marks it read-only. A `readOnlyHint` annotation from the server is shown as a hint but does not decide the classification on its own, because a custom server controls its own annotations. A changed tool schema (rug-pull check) resets that tool's classification to outbound until the user reviews it again.

**Tool classification (**new** field per server and tool).**

```
ToolClass { server, tool, class: read|outbound|unknown, set_by: preset|user|default, schema_hash }
```

- Built-in catalog entries ship with a classification per tool.
- Custom servers start with every tool `unknown`, which the gate treats as outbound.
- The user can mark a tool read-only, per tool, in the User MCP servers section of Settings (`Settings.tsx`, `UserMcpSection`). The outbound classifier in 4.7 reads this table before its name-based rules.

**Where connections live.**
- **Laptop daemon.** Server definitions, OAuth tokens and secrets, tool lists and classifications are all on the laptop, in `.taskmaster/mcp_servers.json` and the OS keychain.
- **Phone.** Sees only status: connector name, account label, state, and which bots have it enabled. That status can sync through the existing `tm_cloud_state` table (`supabase.rs` ~55, namespace per kind) or a small **new** `tm_connectors` table. Secrets, tokens and headers never sync to Supabase. Connecting or reconnecting a connector is done on the laptop; the phone can request it but cannot complete a sign-in.

**Offer during onboarding.** When a bot's first task needs a connector that is not connected, the bot says so in one line and shows a `connect` card (**new** card kind next to the four in 4.1) with Connect and Not now. It does not paste sign-in links.

**Tests and done criteria.**
- Catalog: every catalog entry installs through the preset route and probes; the table's read and outbound split matches the shipped classification.
- Secrets: a custom server added with a bearer header or secret env stores no secret value in `mcp_servers.json`; the API response for the server list contains no secret; a synced phone status row contains no secret.
- Per bot: a bot with an empty `custom_mcps` gets no user MCP servers; a named list gets only those; `"*"` gets all enabled.
- Classification: an unknown custom tool becomes a draft, never a direct call; marking it read-only lets it run; a schema change resets it to outbound.
- Health: expired OAuth shows `needs sign-in`; a stopped stdio server shows `unreachable`; Reconnect restores `connected`.
- Outbound: red-team as in Phase 4, with a custom server whose tool is named like a read but sends.
- Done when every catalog connector in the table (proposals included only if accepted) can be connected on the laptop, enabled per bot, used for a read, and gated for an outbound call, and a custom server can be added by URL and by command.

## 5. Phased roadmap

Sizes follow the voice plan: S under 150 lines, M 150 to 500, L more. Phases are shippable alone. The Pixel benchmark starts first and runs in parallel because it decides how big the phone work is.

| Phase | Scope | Size | Depends on | Verified by |
|---|---|---|---|---|
| V0 | Pixel 9a benchmark (voice plan Phase 0): sherpa-onnx demo APKs, 30-50 recorded commands, go, tune or no-go | S, mostly measuring | none | Table of numbers against the voice plan's thresholds. Runs in parallel with Phases 1 to 3 |
| 1 | Reply flow: triage (inline or job), one-line acknowledgement, completion message with push, hand-off option renderer in plain text | M | none | Daemon tests next to `computer_team.rs` ask and steer tests. Manual: "what's 2+2" makes no job card; a research task shows the ack in under 1 second and a completion push |
| 2 | Cards and onboarding: `bot_cards` store, routes, `question` kind, onboarding state, skip-if-assignment, card renderer on web, new-bot flow | M | 1 | Tests: stops asking after a task, skip works, existing bots untouched. Manual walkthrough 1.1 on web |
| 3 | Pages: `page` artifact, `page_publish`, `PageView` (private, local only) | M | 1 | Test a 30-row table renders; no public route serves a page; chat message stays within 3 lines. Walkthrough 1.2 |
| V1 | Laptop local voice (voice plan Phase 1): resident faster-whisper and Kokoro, Silero endpointing, web and Orb capture and playback | M | V0 informs; independent of 2 and 3 | Latency log within the laptop budget; the web drop-mid-job gap fixed |
| 4 | Drafts and approval: outbound classifier, `draft` card, send route, audit record, hand-off "only you" wording | M | 2 | Tests that a classified tool never executes without the send route; replay equals stored payload; edit changes payload. Red-team script: prompt tries to send directly, via a second tool, via a teammate bot. Walkthrough 1.3 |
| 5 | Memory and tasks: global memory "Noted" line with undo, task records with resume body, task list | M | 1 | Tests that a fact saved by one bot is recalled by another, undo, resume from body after a restart |
| 6 | Routines as offers: `routine_offer` tool, `offer` card, agent creation gated, routine output to drafts and inbox, bot page routine list | M | 2, 4 | Test that no routine is created without the card's Set up; a routine run with an outbound tool yields a draft and no send. Walkthrough 1.4 |
| V2 | Phone app voice (voice plan Phase 2): Expo native module over sherpa-onnx, on-device STT and TTS, bot-session client methods, speak replies and events | L | V0 go | Pixel 9a: phone to laptop through Supabase and the Wi-Fi fast path, where only text crosses the network (check that no audio is uploaded to Supabase) |
| 7 | Mobile bot chat over the Supabase link (new `tm_bot_messages` table, `computer.ask` / `computer.steer` relay command kinds, row-level security for new tables): card renderer, page reader, draft inbox, completion push. Mobile can start, ask, steer, cancel without voice | M | 2, 3, 4 (can start on the session methods from V2 earlier) | Manual on device; typecheck with `tsconfig.typecheck.json` |
| V3 | Voice behaviours (voice plan Phase 3 plus this plan): barge-in, shared routing, spoken acknowledgement, card answers by voice, spoken completions, voice send flow | M | V1 or V2, 2, 4 | Voice-send test set (section 7); barge-in under 150 ms; Walkthroughs 1.1 to 1.4 by voice |
| 8 | Calibration and quality: shared honesty block, checks in `eval_suite.rs`, `feed` trigger, polish, settings | M | most of the above | Eval pass rate on the calibration checks; feed trigger test with a local test URL |
| 9 | Watch engine (section 4.12): source adapters (MCP when connected, URL/RSS polling otherwise), seen-store with cursors, story grouping, budgets, cheap filter, alert/digest/silent thresholds, run history, backoff and pause, relay rows in `tm_bot_messages` | L | 4, 6; `feed` trigger from 8; 7 for the phone | Tests in 4.12 (dedup, cursor resume, quiet run, thresholds, adapter fallback, no send, backoff); walkthrough 1.6 unattended for a day |
| 10 | Connectors (section 4.13): built-in catalog presets (X public reads, X account, Gmail, Google Docs/Drive, Notion, Render, finance reader; Calendar, Slack as proposals), custom MCP form with secrets to the vault, per-bot enable, tool classification table, health and reconnect states, connector status sync to the phone | L | 4 | Tests in 4.13 (no secret in config, API or sync; per-bot filtering; unknown custom tool draft-gated; schema change resets; health states) |
| V4 | Voice polish (voice plan Phase 4) | S | V3 | Latency summary in Settings; plain-text voice state line |

Suggested order if one person builds it: V0, 1, 2, 3, V1, 4, 5, 6, V2, 7, V3, 8, V4. Phase 9 comes after 8, or right after 6 and 4 if watches matter more than polish. Phase 10 (connectors) needs Phase 4 (drafts) and should come before Phase 9, because the watch engine's MCP adapter uses the catalog. Phases 3 and V1 can run side by side, as can V0 and everything else. Phase 4 is the one not to skip or reorder, since 6 and V3 lean on it.

Small items from the decisions: the default bot check and the collapsed `team` card for bot-to-bot messages are part of Phase 2 (cards). The Supabase link for mobile (new table, relay command kinds, row-level security) is part of V2 and 7.

## 6. Interface rules (Naren's taste)

- Dark mode is monochrome. No hue accents (no pink, no yellow or ember). Light mode follows the tokens in `docs/DESIGN_SYSTEM.md`.
- Icons are bare glyphs with no tile backgrounds.
- Status ("Working", "Waiting on you", "Draft ready", "Done") is plain text, never in a rounded pill. This includes the handoff category label that currently uses `comp-handoff-pill`.
- Option cards are rows or lines with tap targets, not pill buttons.
- Own wording. Do not copy T3 Code wording, and do not call anything "Grok Bot" in product copy. In the docs the reference is just "the reference assistant".
- Home composer, gallery and recent cards stay as agreed earlier; this plan adds surfaces only inside a bot's page and chat.

## 7. Safety rules

### 7.1 Never send without a human

1. Outbound actions (post, reply, DM, email send, purchase, anything done under the user's name) are never executed by the model. The model can only create a draft. Send is a daemon route that the model cannot call.
2. Drafts do not expire into a send. An unanswered draft stays open and then closes without sending.
3. Routines and watches that run unattended can only produce drafts. A routine cannot be given a "send automatically" option in this plan. If Naren ever wants one, it needs its own design and a per-routine, per-channel switch he sets himself.
4. A teammate bot cannot send on another bot's behalf. `handoff_to_bot` passes a task, never an approved draft.
5. Every draft and decision is logged: who (tap, voice, typed), when, exact text, channel.
6. Secrets and passwords are never spoken, never taken by voice and never saved to memory.
7. Steps only the user can do (account creation, captcha, payment, login) are hand-offs, and the bot says it will not do them. It never tries to get around a sign-up.

### 7.2 Voice sends

Ambient speech (TV, a colleague, a hands-free mic left on) must never send. Rules:

- **Setting, decided: "Sending by voice"** (**new**, a user setting, default off). The user picks one of two modes.
  - **Tap-to-send (default):** voice can create, read back, edit and discard a draft, but cannot send it. The Send button needs a deliberate tap (on the phone, a tap on the card; on desktop, a click). If the user says "send it now" in this mode, the bot answers "Sending needs a tap on the card" and does nothing else.
  - **Voice send (switched on by the user):** the push-to-talk, read-back and exact-phrase flow below is allowed, next to tap.
- **Voice send flow.** It needs all of:
  1. The mic is in push-to-talk or the user just pressed the mic. Hands-free listening is not enough on its own.
  2. The bot reads the exact draft back and the channel ("To your X account: 'Thread one of five ...'").
  3. The user then says the explicit phrase "send it now". A bare "yes", "ok", "post it" or "go ahead" does not send. The phrase comes only in the 15 seconds after the read-back.
  4. Any edit, new utterance in between, or a changed draft resets the flow.
  5. The phone also shows the card, and the transcript of the confirm phrase is logged next to the draft.
- **Regardless of the setting,** sends to more than one recipient (many recipients, mass DMs) and anything involving money are tap-only, always.
- Discard, edit, read-back and "not now" by voice are always allowed. They cannot cause an outbound action.

### 7.3 Voice more generally

- Barge-in stops speech but never cancels or approves anything (as in the voice plan).
- "Stop the job" asks for a spoken yes unless the phrase was explicit, as in the voice plan.
- Audio stays on the device that captured it. Only text goes between phone and laptop, through Supabase or the direct Wi-Fi fast path. The cloud provider path is a fallback only for a speech stage the device cannot run, and that is the one case where audio can leave the device (voice plan, "Connection and fallbacks"). The voice state line shows `Voice: cloud fallback` when this happens.
- **Supabase security:** every table has row-level security keyed on a signed-in user who is actively paired to the machine (`is_paired_for_machine`, `tm_paired_phones.revoked_at`). New tables for bot messages and cards get the same policies. Revoking a phone takes effect on its next request. The laptop daemon's Supabase secret key stays in the OS keychain; phones hold only the publishable key and their own user session. No audio is stored in Supabase (the `taskmaster-screens` bucket is for images). A draft's Send decision made on the phone is a normal card answer and passes the same checks as on the laptop; the model still cannot send.
- The speaker's output is not a command source: an echo guard is required so the bot cannot hear its own read-back as "send it now". This is a must-pass test in V3.

### 7.4 Process

- Bot onboarding data, memory and tasks are private. Cards, drafts and pages are stored locally under `~/.taskmaster`. Chat messages, cards and job events are also synced to the user's Supabase project so that phone and computer show the same history (decided). Pages themselves stay local; only their titles and links sync.
- Pages are private and local only for now, with no public links (decided). A public share could come later; it would then be explicit, signed, redacted and expiring, with revoke.
- No model weights and no secrets in git. The existing rules on `secrets.env`, `commons.env`, `vps_key`, `google-oauth-client.json` and `tauri-signing/` stay.

## 8. Risks

- **Triage mistakes.** An inline answer that needed tools, or a job for a trivial question. Mitigation: inline answers can escalate to a job in the same turn; log misses and tune.
- **Outbound classifier gaps.** MCP tool names are not uniform. Mitigation: deny by default for tools of an unknown connector that look like writes, show the draft for them too, and let Naren mark a tool as read only.
- **Mobile is the biggest build.** There is no bot chat there and no native module. Phases V2 and 7 are the largest and need a dev build.
- **Prompt growth.** Global memory plus persona plus calibration block raises the prompt size. Mitigation: cap memory at 16 entries, keep the calibration block short.
- **Watch noise or misses.** Thresholds set too low flood the user; set too high, they miss news. Mitigation: start conservative, show scanned/kept counts in the run history, let the user tune thresholds by chat.
- **Seen-store growth.** Mitigation: retention window and laptop-only storage.
- **Card overload.** Too many cards feels like a form. Mitigation: onboarding is two questions at most, one at a time, with Skip.

## 9. Decisions and open questions

### Decided (Naren, Dec 10 2026)

| # | Question | Decision |
|---|---|---|
| 1 | Outbound channels | Every MCP connector the bot has. The draft and approval card is generic over connector tools. |
| 2 | Default bot | A bot named Taskmaster always exists and cannot be deleted. It is the default chat. Other bots are optional and created by conversation. |
| 3 | Memory | Global: one store shared by all bots, no per-bot split. |
| 4 | News and topic watches | URL polling. No paid X API. |
| 5 | Phone to laptop link | The existing Taskmaster Supabase project is the primary link, syncing text between phone and computer like a chat app, from anywhere. Direct local Wi-Fi is a fast path on the same network. Audio stays on device; the cloud provider path is a fallback only for a speech stage the device cannot run. |
| 6 | Bot-to-bot messages | Visible to the user inside a collapsed card in the chat. |
| 7 | Page visibility | Private for now: local only, no public links. A public share could come later. |
| 8 | Voice send | A user setting with both modes. Default tap-to-send: voice can create and edit a draft but not send it. The user can switch on voice send, which uses push-to-talk, a read-back and the exact phrase "send it now". Multi-recipient and money actions stay tap-only whatever the setting. |

### Still open

For the watch engine (section 4.12), none of these change the decisions above:

1. Default schedules and hours for a breaking-news watch (for example every 30 minutes between 8 AM and 11 PM, digest at 9 AM), and whether quiet hours apply overnight.
2. Default alert and digest thresholds, and whether a digest is on by default or only alerts.
3. Which feed URLs a news watch should use by default when no connector is connected.
4. Retention for the seen-store (proposed 14 days) and how many failures before a watch pauses (proposed 5).

For connectors (section 4.13):

5. Are Google Calendar, Slack and Linear wanted as bot connectors, or left for later?
6. Should legacy HTTP+SSE MCP servers (the older two-endpoint kind) be supported, or only Streamable HTTP and stdio?
7. Should a new optional bot start with no connectors (proposed) or with all of them, like the default Taskmaster bot?
8. For X, should public reads use a connector the user connects, or only URL polling when none is connected (as 4.12 plans)?

# Voice assistant plan: free, local voice

Status: plan, Dec 10 2026. Branch `feat/bots-background`. Nothing here is built yet. This replaces the earlier hosted Grok Voice plan.

Updated Dec 10 2026 with Naren's decisions. Clarified later the same day: the phone-laptop link goes through the existing Taskmaster Supabase project, the way a chat app syncs between phone and computer. Direct local Wi-Fi is a fast path when both are on the same network. The cloud provider path is a fallback only for a speech stage the device cannot run. See "Connection and fallbacks" in section 3.

Goal: talk to a Taskmaster bot by voice, from the phone or the laptop, interrupt it mid-sentence, and ask for progress or steer while its work keeps running in the background. Every voice component (speech-to-text, voice activity detection, text-to-speech, the phone-to-laptop link) runs locally on open-source software. The only part that may cost money is the brain, which is any LLM from any provider through the existing bot and job loop.

Dropped alternative: the earlier plan used xAI's Grok Voice Agent API as a paid, hosted speech-to-speech front desk (about $0.05–0.08 per minute, audio sent to the provider). It is dropped in favour of the local design below.

## 1. What exists today

Voice is batch: record, upload, transcribe, synthesize a whole WAV, play it.

| Piece | Where | What it does |
|---|---|---|
| Mic capture, VAD, playback (web, desktop, Orb) | `web/src/voice.ts` (`VoiceController`) | Browser `SpeechRecognition` for interim text, `MediaRecorder` for audio. Hands-free ends an utterance after 1450 ms of silence (~line 337). `speak()` (~182) fetches a full WAV from `POST /api/computer/voice/speak` and falls back to `speechSynthesis`. |
| Cloud STT / TTS | `crates/tm-daemon/src/meet.rs` `transcribe_audio_bytes` (~750), `synthesize_speech_wav` (~656) | OpenAI `whisper-1` or Gemini for STT; OpenAI `gpt-4o-mini-tts` or `espeak-ng` for TTS. Routes `/api/computer/voice/transcribe` and `/api/computer/voice/speak` (`api.rs` 883, 882). |
| Offline STT | `crates/tm-daemon/src/voice.rs` | Finds `whisper-cli`, `whisper-cpp`, `faster-whisper` or `whisper` and spawns it per request on a temp file, so the model reloads every time. Status at `GET /api/voice/status`. |
| Orb | `web/src/pages/Orb.tsx`, `desktop/src-tauri/src/main.rs` (`toggle_orb_inner` ~137, tray ~330) | Floating overlay using the same `VoiceController`; utterances call `sendMessage` (~55). |
| Mobile | `mobile/src/voice/steering.ts`, `mobile/src/voice/symbolGrounding.ts`, `mobile/src/screens/RunsScreen.tsx`, `RunDetailScreen.tsx` | Expo app (SDK 53). Hold-to-speak records with `expo-av`, uploads audio to the daemon (or the Supabase `voice.transcribe` relay), then `groundVoiceTranscript` snaps words to repo paths from `/api/files`. `TaskmasterClient` has three tiers: Tier 1 direct on the local Wi-Fi network, Tier 2 Supabase Realtime, and Tier 3 the Supabase durable command queue. |
| Bot voice fields | `crates/tm-daemon/src/bots.rs` | `voice` (~362, default `alloy`), `auto_speak` (~364). |

Gaps that block a voice conversation:

1. **Voice is dropped mid-job on the web.** `onTranscript` (~628) calls `sendPrompt`, which returns early when `activeSession.status === "running"` (~1011). Only the keyboard path routes to ask or steer (~1281–1290, `askJob` ~1339, `steerJob` ~1360, `parseSteerCommand` in `web/src/botJob.ts`).
2. **Mobile talks to the run APIs, not the bot job loop.** `mobile/src/transport/client.ts` has `createRun`, `sendNote`, `cancelRun`, but no methods for `/api/computer/sessions/{id}/ask|steer|cancel`.
3. **Only the final reply is spoken** (`AssistantWorkspace.tsx` ~651–656). Milestones and hand-offs are visible only in `BotJobCard.tsx`.
4. **The offline STT engine reloads per request** and the TTS path is a cloud API unless `espeak-ng` is used.

## 2. The job loop voice plugs into

Already built; voice is just another way to call it.

| Action | Daemon call (`computer_team.rs`) | HTTP (`api.rs`) |
|---|---|---|
| Ask ("progress?") | `ask` (~1102), `ask_digest` (~1089). Progress questions are answered from milestones with no model call (`bot_jobs::is_progress_question` ~242, `digest_answer` ~264). | `POST /api/computer/sessions/{id}/ask` (811) |
| Steer | `steer` (~894), delivered with the worker's next tool result (`bot_jobs::inject_steers` ~331; 45 s restart fallback) | `.../steer` (812) |
| Stop | `cancel` (~756), leaves a final message | `.../cancel` (810) |
| Hand-off answer | `resume_handoff` (~855) | `.../resume` (809) |
| Start a task | `start_for_bot` (~1495) | `POST /api/computer/sessions` (800) |
| Milestones, events | `add_milestone` (~1073), `report_milestone` tool (~2755), `emit_stream` (~556) | `GET .../sessions/{id}/stream` (SSE, 967) |

The brain is whichever provider the bot is configured with. Nothing in this plan depends on a specific LLM vendor.

## 3. Design

| | Phone (Pixel 9a, Tensor G4) | Laptop (RTX 4060 8 GB, 14 GB RAM, 16 threads) |
|---|---|---|
| STT | sherpa-onnx streaming Zipformer (int8), endpointing by Silero VAD. Alternative: Moonshine (English) if Zipformer misses too many project words. | faster-whisper, `distil-large-v3` or `small.en`, int8, kept warm on the GPU. whisper.cpp is the CPU fallback. |
| VAD | Silero VAD (through sherpa-onnx) | Silero VAD |
| TTS | Kokoro-82M ONNX on-device (through sherpa-onnx) | Kokoro-82M (ONNX Runtime with CUDA, or sherpa-onnx on CPU) |
| Barge-in | Local: VAD hears the user, playback stops | Local, same rule |
| Used by | Mobile app | Web UI, desktop app, Orb |

- **Brain:** the existing bot and job loop, any LLM from any provider.
- **Phone to laptop:** text only, through the Taskmaster Supabase project (primary link, works from anywhere), or directly over local Wi-Fi when both devices are on the same network (fast path). Audio normally never leaves the device.
- **Symbol grounding on both STT paths:** the transcript is matched against project and file names and commands before it reaches the bot, so "bot jobs R S" becomes `bot_jobs.rs`. The phone uses `mobile/src/voice/symbolGrounding.ts`; the laptop gets the same matching as a daemon pass (port to Rust, or run the TS logic in the web client before sending).

```
PHONE (Pixel 9a)                              LAPTOP
mic ─▶ Silero VAD ─▶ Zipformer (streaming)     mic ─▶ Silero VAD ─▶ faster-whisper (GPU)
          │                                            │
          ▼                                            ▼
   grounding ──── text only, Supabase ────▶   grounding
                                               │ route: new task / ask / steer / stop
                                               ▼
                                   bot + job loop (any LLM)
                                               │ reply text, milestones, hand-offs
          ┌──────── text only, Supabase ◀─────┘
          ▼                                            ▼
   Kokoro on phone ─▶ speaker               Kokoro on laptop ─▶ speaker (desktop, Orb)
```

### Connection and fallbacks (decided Dec 10 2026, link clarified the same day)

**Primary link: the existing Taskmaster Supabase project.** Like a chat app that syncs between phone and computer, the phone and the laptop daemon both sign in and exchange **text only** through Supabase. It works from anywhere, not just at home, and the chat history syncs across devices.

What exists today (checked on 47e652d, no secrets read):

| Piece | Where | State |
|---|---|---|
| Daemon relay | `crates/tm-daemon/src/supabase.rs` | Heartbeat, snapshot push and a phone command poll loop (every 2 s when active, 8 s idle). Connect routes under `/api/connect/supabase*`. |
| Schema | `supabase/migrations/001_taskmaster_phone_bridge.sql` | Tables `tm_machines`, `tm_paired_phones`, `tm_pairing_offers`, `tm_runs`, `tm_computer_state`, `tm_interactions`, `tm_commands`, `tm_user_memories`, `tm_cloud_state`. Seven are in the `supabase_realtime` publication. |
| Command kinds | `supabase.rs` dispatch | `computer.start`, `computer.resume`, `computer.cancel`, `bot.upsert`, `memory.save`, `voice.transcribe` and others. There is no `computer.ask` or `computer.steer` yet. |
| Phone auth | `tm_paired_phones.user_id` → `auth.users`, RPC `claim_phone_pairing` | A signed-in Supabase user redeems a one-time hashed pairing code. Row-level security uses `is_paired_for_machine(machine_id)` on every table. |
| Mobile tiers | `mobile/src/transport/client.ts` | Tier 1 direct Wi-Fi, Tier 2 Supabase Realtime (Phoenix WebSocket on `tm_runs`), Tier 3 `tm_commands` queue, with automatic demotion. |
| Storage | bucket `taskmaster-screens` (private) | Screenshots and run previews only. |
| Push | `crates/tm-daemon/src/push.rs` | Web Push and ntfy, local to the daemon; not wired to Supabase. |

Design:

- **Text through Supabase:** bot chat messages, cards, job events and milestones travel as rows. Two new tables (**new**, in a second migration): `tm_bot_messages` (one row per chat message or card change, with `machine_id`, `bot_id`, `session_id`, `seq`, `role`, `text`, `card_json`) and a reused `tm_commands` for phone-to-laptop actions (start, ask, steer, cancel, answer card). Laptop-to-phone events can be rows in `tm_bot_messages` or in `tm_computer_state.sessions_json`. Realtime delivers them live. The `seq` column lets a client catch up after being offline, so history is complete.
- **Fast path:** the direct local Wi-Fi connection (Tier 1) is used when both devices are on the same network. The client picks the fastest working tier and falls back to Supabase automatically (`withAutoFallback` in `client.ts`).
- **Pairing and auth:** the phone signs in to Supabase as the user and redeems the one-time pairing code with `claim_phone_pairing`. Only paired, non-revoked users can read or write that machine's rows (row-level security). Revoking a phone sets `revoked_at`. The laptop's LAN listener stays bound to the local network.
- **Audio:** stays on the device that captured it. Supabase stores no audio, and the screens bucket is for images only. The only exception is the speech-stage fallback below.
- **Fallback, only for a stage the device cannot run:** if the phone cannot run STT (no-go in Phase 0, model not downloaded, throttling), that stage goes to the cloud provider STT. If it cannot run TTS, the reply is spoken by the provider TTS. The existing `voice.transcribe` relay command and the `/api/computer/voice/transcribe` route carry the audio to the daemon, which calls the provider. This is the existing provider path and may cost money. The voice state line shows `Voice: cloud fallback`.
- **Cost of a fallback:** the local design is free, but the provider path uses the configured cloud providers and can cost money. The fallback is used only when a stage cannot run on the device; a setting shows when one was used (plain text, `Voice: cloud fallback`).
- **Laptop unreachable:** if the laptop daemon is off, the text is still written to Supabase and queued. The phone shows "Laptop offline, message queued" and it is delivered when the daemon is back. There is no cloud brain in this design; the bot and job loop runs on the laptop.

### Integration points to build

- **Phone native module.** sherpa-onnx ships an Android AAR with a Kotlin API for streaming ASR, VAD and Kokoro TTS. The Expo app has no native module yet (no `modules/` or `android/` directory is committed), so this needs a local Expo module and a dev build (`expo prebuild`), not Expo Go. Models are downloaded once into app storage and are not bundled in the APK.
- **Laptop speech service.** A small resident process (Python, faster-whisper plus Kokoro) that the daemon starts on demand and talks to over a local socket, so models stay loaded. `voice.rs` becomes the launcher and health check instead of a per-request CLI spawn. New daemon routes for local transcription of desktop/Orb utterances and for local TTS audio, alongside the existing cloud routes, which stay as a manual opt-in only.
- **Desktop and Orb** (`web/src/voice.ts`, `AssistantWorkspace.tsx`, `Orb.tsx`): capture 16 kHz PCM in an AudioWorklet, send it to the laptop speech service, play back Kokoro audio as it streams.
- **Mobile text client** (`mobile/src/transport/client.ts`): add methods for the bot session routes above, through Supabase (primary), with direct local Wi-Fi as the fast path, after pairing.

### Routing a spoken turn

One shared decision, used by the composer, web voice, Orb and mobile:

| Spoken text | Job state | Goes to |
|---|---|---|
| New task | none running | `POST /api/computer/sessions` (`start_for_bot`) |
| "how's it going", "progress?" | running | `ask` (no model call for progress questions) |
| Other question | running | `ask` with the bot's model |
| "also add...", "steer: ..." | running | `steer` |
| "stop", "wait" while the bot is speaking | any | barge-in only, not a job cancel |
| "cancel the job" / "stop the job" | running | `cancel` after a spoken "Stop the job, yes?" unless the phrase was explicit |

Drafts and sending (decided Dec 10 2026, see `bots-end-goal-plan.md` section 7.2):

| Spoken text | Setting "Sending by voice" | Result |
|---|---|---|
| "draft a post...", "read it back", "shorten the second post", "discard" | either | Works. Voice can create, read back, edit and discard drafts. |
| "send it now" (or "post it", "yes") | tap-to-send (default) | Does not send. The bot says "Sending needs a tap on the card." |
| "send it now", after push-to-talk and a read-back | voice send switched on | Sends, only within 15 s of the read-back and only if nothing changed in between. |
| Any send to more than one recipient, or involving money | either | Tap-only, always. |

Secrets, passwords and 2FA codes are never taken by voice. For a `needs_human` hand-off in a secret category the bot says "I've put it on your screen".

## 4. Latency budget

From the moment the user stops speaking to the first audio of the reply. Targets, to be measured in Phase 0 and Phase 1.

| Stage | Phone | Laptop (desktop / Orb) |
|---|---|---|
| Endpointing (Silero silence after speech) | 250–400 ms | 250–400 ms |
| STT final result | 50–150 ms (streaming, mostly decoded already) | 100–250 ms (faster-whisper int8, short utterance) |
| Grounding | < 10 ms | < 10 ms |
| Text to laptop and reply text back, direct local Wi-Fi | 5–30 ms | 0 |
| Text to laptop and reply text back, Supabase Realtime or command queue (estimate) | 50–150 ms; queue polling adds 0–2 s while the daemon is active (2 s poll) | 0 |
| Brain: short spoken answer, first sentence | 200–500 ms | 200–500 ms |
| Kokoro time to first audio | 100–300 ms | 30–100 ms |
| **Total** | **about 0.6–1.4 s** | **about 0.6–1.3 s** |
| **Total, on the Supabase link (estimate)** | **about 0.7–1.5 s, plus up to 2 s if the phone's action waits for the daemon's 2 s command poll** | 0 |
| **Target** | **0.7–1.2 s** | **0.7–1.2 s** |

Rules that keep it inside the target:
- Replace the fixed 1450 ms silence timer with Silero endpointing (start at 300 ms of silence, tune in Phase 0).
- Speak the first sentence as soon as it is ready; do not wait for the full reply.
- Long work is not waited on: for a new task the bot says one short line ("On it") and keeps working in the background; progress is asked for by voice.
- Progress questions skip the model entirely (`is_progress_question`).

## 5. Phases

Sizes: S is under 150 lines, M is 150–500, L is more.

### Phase 0: Pixel 9a benchmark (go / no-go)

Use sherpa-onnx's prebuilt Android demo APKs (streaming ASR, VAD, TTS) before writing app code. Test set: 30–50 recorded commands with project and file names ("open bot jobs rs", "steer the daemon to add logging").

| Measure | Go | Tune | No-go |
|---|---|---|---|
| STT real-time factor (processing time / audio length) | ≤ 0.3 | 0.3–0.6: smaller Zipformer | > 0.6 |
| STT final delay after endpoint | ≤ 150 ms | 150–300 ms | > 300 ms |
| Word errors on project / file names (after grounding) | ≤ 10% | 10–20%: try Moonshine | > 20% with both |
| Kokoro time to first audio (one short sentence) | ≤ 300 ms | 300–600 ms: int8 model, synthesize the first clause only | > 600 ms |
| 20 min hands-free session: battery and thermals | no throttling, < 10% battery | mild throttling: fewer threads | sustained throttling or > 20% battery |

Outcome: pick Zipformer or Moonshine, pick Kokoro precision, set the endpoint silence. If STT or TTS is a no-go on the phone, that stage falls back to the cloud provider path (provider STT or TTS through the daemon or the relay), or to the laptop's local speech service when it is on the same Wi-Fi. This means audio for that stage can leave the phone, which is accepted as the fallback; it is shown in the voice state line.

### Phase 1: laptop local voice

| # | Task | Files | Size |
|---|---|---|---|
| 1.1 | Resident speech service: faster-whisper int8 on the GPU, Silero VAD endpointing, Kokoro TTS with sentence streaming; whisper.cpp CPU fallback | new service, `crates/tm-daemon/src/voice.rs` | M |
| 1.2 | Daemon routes and `/api/voice/status` fields for local STT/TTS engine and model | `api.rs`, `api/ops.rs`, `voice.rs` | S |
| 1.3 | Web client: AudioWorklet capture, streaming playback, replace the 1450 ms timer | `web/src/voice.ts` | M |
| 1.4 | Grounding pass on laptop transcripts | `voice.rs` or web client, port of `symbolGrounding.ts` | S |
| 1.5 | Latency log per turn (end of speech to first audio, per stage) | speech service | S |

Exit: desktop and Orb talk and answer by local voice; p50 within the laptop budget.

### Phase 2: phone app integration

| # | Task | Files | Size |
|---|---|---|---|
| 2.1 | Local Expo module over sherpa-onnx (streaming ASR, Silero VAD, Kokoro TTS), model download on first use | new module under `mobile/` | L |
| 2.2 | Replace upload-and-transcribe in push-to-talk with on-device STT; keep grounding | `mobile/src/voice/steering.ts`, `RunsScreen.tsx`, `RunDetailScreen.tsx` | M |
| 2.3 | Text client for bot sessions: start, ask, steer, cancel, events, through Supabase (new `tm_bot_messages` table and `computer.ask` / `computer.steer` command kinds) with direct local Wi-Fi as the fast path | `mobile/src/transport/client.ts` | M |
| 2.4 | Speak replies and job events on the phone with Kokoro | new module, screens | M |

Exit: phone to laptop conversation from any network through Supabase, where only text crosses the network, and history syncs across devices.

### Phase 3: barge-in and steer / ask voice commands

| # | Task | Files | Size |
|---|---|---|---|
| 3.1 | Barge-in on phone and laptop: VAD during playback stops audio within 150 ms, echo guard against speaker bleed | phone module, `web/src/voice.ts` | M |
| 3.2 | Shared routing of spoken turns (table in section 3), fixing the web voice drop mid-job | `AssistantWorkspace.tsx`, `botJob.ts`, mobile screens | M |
| 3.3 | Stop confirmation and the no-secrets-by-voice rule | routing code | S |
| 3.4 | Speak blocked, hand-off, done and failed job events once; milestone narration opt-in and rate-limited | daemon stream subscription, clients | M |

Exit: interrupt the bot, ask for progress, steer and stop by voice from both devices.

### Phase 4: polish

- Tune endpoint silence, TTS voice per bot (`bots.rs` `voice`), and speech style (short sentences, no markdown or URLs read aloud).
- Plain-text voice state line on the job card (`Voice: listening`, `Voice: speaking`), monochrome, no pills, `Voice: cloud fallback`).
- Latency summary in Settings.
- Optional local wake word, later.

## 6. Licenses and cost

Checked Dec 10 2026.

| Component | License | Cost |
|---|---|---|
| Kokoro-82M (weights and ONNX exports) | Apache-2.0 | Free |
| sherpa-onnx | Apache-2.0 | Free |
| Moonshine (English models and streaming models) | MIT (legacy non-English non-streaming models are non-commercial; not used) | Free |
| Silero VAD | MIT | Free |
| faster-whisper, CTranslate2, Whisper weights | MIT | Free |
| whisper.cpp | MIT | Free |
| Supabase link (primary), Auth, Realtime, tables | Existing Taskmaster Supabase project | Free tier has limits on database size, Realtime messages and monthly active users; check the current quotas in the Supabase dashboard before relying on it |
| Direct local Wi-Fi fast path and pairing | Built into Taskmaster (`/api/pair`, `/api/pairing`) | Free |
| Cloud provider fallback (STT, TTS, LLM) | Existing provider accounts | Only when a fallback is used; whatever the provider charges |
| Brain LLM | Depends on provider | Whatever the chosen provider charges; out of scope here |

Watch item: Kokoro's usual phonemizer, espeak-ng, is GPL-3.0, and some older sherpa-onnx Kokoro bundles ship `espeak-ng-data`. sherpa-onnx has since removed espeak-ng. For personal use this is fine; before distributing builds, pick a Kokoro bundle without espeak-ng data and check the chosen Zipformer model's own license.

Other costs: battery on the phone and electricity on the laptop. No paid voice API is used.

## 7. Risks

- **Phone speed and heat.** Answered by Phase 0 before app work starts.
- **Endpointing too eager or too slow.** Silero silence threshold is tuned on the recorded test set; push-to-talk stays available.
- **Project names misheard.** Grounding fixes known names; Phase 0 compares Zipformer and Moonshine on them.
- **Brain latency.** Outside the voice layer. Short spoken answers and "On it" acknowledgements keep the turn feeling quick.
- **Expo native module effort.** Needs a dev build; budget the largest share of Phase 2 for it.
- **Queue lag on the Supabase link.** The daemon reads new phone commands by polling `tm_commands` every 2 s when active. Subscribing to Realtime inserts on the daemon side instead would remove that wait; it is a small change to check in Phase 2.
- **Laptop GPU memory.** faster-whisper int8 plus Kokoro should fit in 8 GB next to normal desktop use; if not, use `small.en` or run Kokoro on CPU.

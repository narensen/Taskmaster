# Voice assistant plan

Status: plan, Dec 10 2026. Branch `feat/bots-background`. Nothing here is built yet.

Goal: replace read-aloud TTS with a live, phone-style call. Talk to a bot, interrupt it, hear it answer in natural speech (pauses, "um", "right, so..."), while its real work keeps running in the background job system. Voice is a channel next to text, not a separate bot.

## 1. What exists today

Voice is a batch pipeline: record, upload, transcribe, then synthesize a whole WAV and play it.

| Piece | Where | What it does |
|---|---|---|
| Mic capture, VAD, playback | `web/src/voice.ts` (`VoiceController`) | Browser `SpeechRecognition` for interim text, `MediaRecorder` for audio. Hands-free ends an utterance after 1450 ms of silence (line ~337). `speak()` fetches a complete WAV, decodes it, plays it; falls back to `speechSynthesis`. Text is stripped and cut to 1800 chars. Barge-in only happens when `startListening()` calls `stopSpeaking()`. |
| STT | `crates/tm-daemon/src/meet.rs` `transcribe_audio_bytes` (line ~750) | OpenAI `whisper-1`, else Gemini 2.5 Flash, else browser fallback. Route: `POST /api/computer/voice/transcribe` (`api/ops.rs` ~2468, `api.rs` 883). |
| Offline STT | `crates/tm-daemon/src/voice.rs` | whisper.cpp / faster-whisper / whisper CLI, models in `$XDG_DATA_HOME/taskmaster/models/whisper`. Status at `GET /api/voice/status`. |
| TTS | `meet.rs` `synthesize_speech_wav` (line ~656) | OpenAI `gpt-4o-mini-tts` (voice from bot, default `alloy`), else `espeak-ng`. Route: `POST /api/computer/voice/speak` (`api/ops.rs` ~2413, `api.rs` 882). Keys come from env or the vault via `lookup_api_key` (`meet.rs` 639). |
| Voice Mode UI | `web/src/components/AssistantWorkspace.tsx` | `/voice` toggle (lines ~336, 1123-1146), mic and speaker buttons (~1524-1546). `onTranscript` calls `sendPrompt` in voice mode (~630). A finished job's `final_reply` is spoken once (~652). |
| Orb | `web/src/pages/Orb.tsx`, `desktop/src-tauri/src/main.rs` (`toggle_orb_inner` ~137, tray item ~324) | Floating overlay with the same `VoiceController`; each utterance starts a session with `parent_session_id`. No global hotkey exists. |
| Mobile | `mobile/src/voice/steering.ts`, `symbolGrounding.ts` | Push-to-talk upload to the same transcribe route, then snaps transcribed words to repo symbols. |
| Bot fields | `crates/tm-daemon/src/bots.rs` ~362 | `voice` (default `alloy`), `auto_speak`. |

Why it feels robotic and slow: nothing streams. The reply is only spoken after the whole turn ends, TTS is a separate full-file call, endpointing is a fixed 1.45 s timer, and the model never knows it is in a call.

Gaps that matter for the new design:

1. **Voice utterances are dropped mid-job.** `sendPrompt` returns early when `activeSession.status === "running"` (`AssistantWorkspace.tsx` ~1011). Only the keyboard path routes to ask or steer (~1281-1290). In voice mode, speaking while a job runs does nothing.
2. **Job events are not spoken.** Milestones, hand-offs and asides are only visible in `BotJobCard.tsx`. Only the final reply is read aloud.
3. **No spoken hand-off.** A `needs_human` hand-off (sign-in, 2FA, secret) never reaches the voice channel.

## 2. The job loop voice plugs into

All of this already exists and is exactly what a voice model needs as tools:

| Action | Daemon call | HTTP |
|---|---|---|
| Ask ("progress?") | `ComputerTeamManager::ask` / `ask_digest` (`computer_team.rs` ~1102 / ~1089). Progress questions are answered from state with no model call (`bot_jobs::is_progress_question`, `digest_answer`). | `POST /api/computer/sessions/{id}/ask` |
| Steer | `steer` (~894), delivered with the worker's next tool result (`bot_jobs::inject_steers`) | `.../steer` |
| Stop | `cancel` (~756), leaves a final message | `.../cancel` |
| Hand-off answer | `resume_handoff` (~855). Secret-category notes go to the OS keychain (`ops.rs` ~924). | `.../resume` |
| Start a task | `start_for_bot` (~1495) | `POST /api/computer/sessions` |
| Live events | `emit_stream` / `ComputerStreamEvent` (~355, ~556): `handoff`, status, milestones | `GET .../sessions/{id}/stream` (SSE) |
| Milestones | `add_milestone` (~1073), `report_milestone` tool (~2753), `JobState` in `bot_jobs.rs` | in session JSON |

UI side: `BotJobCard.tsx` renders one card per job (status line from `jobStatusLine`, latest milestone, screen thumbnail, Steer and Stop).

## 3. `.flow` context

`.flow` (`crates/tm-flow`) is the deterministic code graph: per-file shards, `meta.json`, `plan.json`, portable `env.json`, and a derived SQLite index. Bots with the `code` capability already get `FlowTools` when the project has `.flow` or `.git` (`computer_team.rs` ~1922). The voice layer reuses it in two ways: (a) a spoken-length `flow_lookup` tool on top of `crates/tm-flow/src/retrieval.rs`, and (b) symbol grounding of transcripts (port `mobile/src/voice/symbolGrounding.ts` to the daemon so "tm dash daemon" becomes `tm-daemon`).

## 4. Model research (Dec 2026)

Target: under about 500 ms from the user stopping to the first audio. Vendor numbers are time-to-first-audio on a good day; independent end-to-end figures run higher (see notes).

| Option | Latency | Barge-in | Tools | Cost | Local | Notes |
|---|---|---|---|---|---|---|
| **xAI Grok Voice Agent API** (`wss://api.x.ai/v1/realtime`, `grok-voice-latest`) | "Sub-second"; vendor demo shows 412 ms to first audio | `server_vad` gives automatic barge-in | Custom functions, MCP, web/X search; parallel calls; async-friendly | $0.05/min audio on the docs page, $0.08/min on the product page; $0.004 per text message sent | No | Same OpenAI-style event protocol; 24 kHz PCM; ephemeral tokens; session resumption; `force_message` for non-interruptible lines. Already our default stack: `XAI_API_KEY` in `crates/tm-harness/src/native_agent.rs` ~227. |
| **Gemini Live** (`gemini-4-live`, launched Dec 2) | Google says 0.39 s to first audio; older 3.8 Live measured around 1.25 s p95 voice-to-voice | Yes; 3.8 "polite interruption" | Best async story: `NON_BLOCKING` calls, model keeps talking while a tool runs; `thinking_level` | About $0.005/min in, $0.018/min out (cheapest) | No | 16 kHz in, 24 kHz out; audio-only sessions are time-capped without compression. |
| **OpenAI Realtime** (`gpt-realtime-2.1`, mini) | About 300 ms claimed; some tests 1.5-2 s end to end | Yes | Strong function calling; mini is weaker | $0.06-0.11/min flagship, $0.02-0.05 mini (token billing; cache matters) | No | Old `gpt-realtime` shuts down Jan 20 2027. Also has GPT-Live at $0.05/min. |
| **Deepgram Voice Agent** | Turn end detected in about 260 ms; per-turn latency report | Yes, model-integrated | Function calling, BYO LLM | $0.075/min standard, $0.05 with own LLM and TTS | Self-host on enterprise only | Good if we want to choose the LLM ourselves. |
| **ElevenLabs Agents** | About 1.04 s measured by a third party (Oct) | Yes | Yes | $0.08/min plus LLM | No | Best voices; TTS models alone are about 75-100 ms (Flash, v4 Turbo). Hosted agent is the priciest per minute. |
| **Kyutai Moshi** (full duplex) | About 200 ms practical on an L4 | Native full duplex | None; weak reasoning | Free | 24 GB GPU (PyTorch), M3 via MLX; English only | Natural overlap and backchannels, but cannot drive our tools. |
| **Kyutai Unmute** (STT + any text LLM + TTS) | TTS about 450 ms (3 GPUs) to 750 ms (1 GPU) | Yes | You build it; they ask for a contribution | Free | 16 GB+ VRAM, x86_64 and CUDA only | Right local shape for us, since the brain stays our bot. |
| **Sesame CSM 1B** | 80-130 ms TTFB in their app | n/a (TTS only) | n/a; their agents had a 6.7% function-call error rate in one test | $7/1M chars hosted or free self-host | Yes (about 1B params) | Most human-sounding open voice, but it cannot generate text, so it is only the "mouth" of a cascade. |
| **Whisper streaming + Kokoro/Piper** | Cascade, realistically 0.8-1.5 s | Build it | Via our LLM | Free | Runs on CPU | Fine as the offline fallback. Natural hesitations are weak. |

Reading the table:

- Only API speech-to-speech models give natural prosody and sub-second turns today. Local full-duplex models need a big GPU and cannot call tools.
- Benchmarks in the sources (Regal, Coval) show cascades still beat speech-to-speech on tool and reasoning accuracy, and that real end-to-end latency is often 0.8-1.5 s. Hitting "feels under 500 ms" will need quick acknowledgements ("mm, checking") and non-blocking tools, not only a fast model.
- The voice model should not do the work. It is the front desk for the job loop we already built.

### Recommendation

**Primary: xAI Grok Voice Agent API as a streaming speech-to-speech front desk. It talks to the user and calls our ask, steer, stop, hand-off and start tools. The bot's real work stays in the existing job system.** It matches Naren's stack and key setup, supports tools and barge-in, and costs about $0.05-0.08/min.

**Second provider behind the same trait: Gemini 4 Live.** It is cheapest and has the best non-blocking tool behavior. Test it in Phase 2. OpenAI Realtime is third.

**Offline fallback: today's whisper.cpp + espeak path**, kept as is. Revisit Unmute only if someone wants fully local voice and has a 16 GB GPU.

Caveats to verify in Phase 1: exact barge-in and truncation event names, whether silence streamed from the mic is billed as audio (gate on VAD or push-to-talk and set `idle_timeout_ms`), and real measured latency on Naren's network.

## 5. Architecture

```
mic ─▶ web/voice-live.ts ──ws──▶ daemon /api/voice/live ──ws──▶ provider realtime API
 ▲        (AudioWorklet,           (VoiceSession per call:          (xAI first)
 │         24 kHz PCM, VAD)         tools, context, transcripts)
 └── playback queue ◀──── audio deltas ◀───────┘
                                   │ tool calls
                                   ▼
          ComputerTeamManager: ask / steer / cancel / resume_handoff / start
                                   ▲
                job events (SSE bus) ── milestone, handoff, done ──▶ spoken by the session
```

- **Daemon owns the provider socket.** The browser, Orb and mobile connect to `GET /api/voice/live` (WebSocket) with a session id. The provider key never leaves the daemon (it is read with `lookup_api_key`). Mic and speaker frames are plain binary PCM. The extra hop is local, so it costs little. `axum` 0.8 and `tokio-tungstenite` are already dependencies; the route needs axum's `ws` feature turned on in `crates/tm-daemon/Cargo.toml`.
- **New module `crates/tm-daemon/src/voice_live.rs`** with a `VoiceProvider` trait (`connect`, `send_audio`, `send_text`, `cancel_response`, `events`) and a first impl for xAI. A `VoiceSession` holds the bot id, the linked job session id (or none), the transcript, and the latency log.
- **One conversation.** A voice session is a thread of ordinary turns. Transcripts of user and bot speech are appended as normal turns on the same `parent_session_id` chain, so the text chat, the Orb and mobile all see them.
- **Voice model tools** (JSON schemas in `voice_live.rs`, each a thin call into `ComputerTeamManager`):

| Tool | Maps to |
|---|---|
| `job_status(question)` | `ask(.., allow_model=false)`. The voice model rephrases the digest. |
| `job_ask(question)` | `ask(.., allow_model=true)` for free-form questions |
| `job_steer(text)` | `steer` |
| `job_stop(reason)` | `cancel` (see confirmation rule below) |
| `answer_handoff(choice)` | `resume_handoff`, only for non-secret categories |
| `start_task(task)` | `start_for_bot` with `parent_session_id` |
| `flow_lookup(query)` | `.flow` retrieval, trimmed to 2-3 spoken sentences |

- **Job to voice.** The session subscribes to the job's stream. By default it only speaks: a `blocked` or `handoff` event, completion, and failure. It speaks them by sending a text item then asking for a response. Handoffs are never skipped. Milestone narration ("logged in", "form filled") is opt-in and rate-limited, to at most one line per 20 s, and never talks over the user.
- **Context.** `session.update` instructions are built once at start (persona and voice from the bot, user memory when enabled, the `.flow/meta.json` summary, and a list of current jobs with their status lines) and kept static. Changes arrive as text items so the provider cache is not broken.
- **Fallback.** No key, no network, or the provider errors: the UI drops to today's `VoiceController` path.

## 6. Integration points

- **Ask:** "how's it going?" calls `job_status`, which answers in one breath from the latest milestone and status line. Anything else calls `job_ask`.
- **Steer:** "also include the PDFs" calls `job_steer`. The worker keeps its progress and reads the note with its next tool result.
- **Stop:** the model asks for a one-word confirmation ("Stop the job, yes?") unless the user clearly said "cancel the job". "Stop" alone, or "wait", while the bot is speaking is treated as barge-in, never as a job cancel.
- **Hand-offs:** "Which account, work or personal?" is spoken and the answer goes to `answer_handoff`. **Secrets, passwords, 2FA codes and payments are never taken by voice.** The model says "I've put it on your screen", the card stays in `needs_human`, and the transcript redacts anything that looks like a code. Confirmation gates (`confirm_all_external`) need an explicit spoken "yes" after the model reads back the exact action.
- **Fix the voice drop** in `AssistantWorkspace.tsx`: route a voice utterance through the same ask or steer decision as the composer when a job is running (extract that logic from ~1281 into one function).
- **Transcripts:** use provider transcription events for the text turns; feed identifiers through symbol grounding when the bot has `code`.
- **Telemetry:** log per turn `speech_end -> first_audio_played` (p50 and p95), tool time, and barge-ins to `computer_logs`, and show a one-line summary in Settings > Voice.

## 7. UX (monochrome, plain text, no pills)

- **Start:** push-to-talk first. Hold a key (default Space when the composer is empty, or `Ctrl+Shift+Space` in the desktop app) or click the existing mic glyph. A second control toggles hands-free (today's Voice Mode). The desktop app gets a global hotkey through the Tauri global-shortcut plugin (none exists in `desktop/src-tauri/src/main.rs` today). A wake word is optional and later (local openWakeWord; a published household benchmark puts it at about 3.5 ms per frame on CPU). Off by default.
- **Barge-in:** the client stops playback the instant local VAD hears the user (target under 100 ms), sends a cancel to the provider, and truncates the assistant text to what was actually heard. The mic uses `echoCancellation`, `noiseSuppression`, and a short ignore window after the bot starts speaking so speaker bleed does not self-interrupt.
- **Speech style:** the instructions ask for short turns, contractions, brief acknowledgements before tool calls ("mm, checking"), and no markdown or URLs read aloud. Don't pad with fake "ums"; let the voice model produce its own hesitations.
- **Job card:** `BotJobCard` gets a `voice` prop. One extra plain-text line under the status line: `Voice: listening`, `Voice: speaking`, `Voice: muted`, `Voice: reconnecting`. No pill, no color, bare mic glyph. During a call the live caption is one dim line (interim transcript), replaced when the turn is final. Transcript turns in the chat carry a bare mic glyph.
- **Orb:** keeps its role as the audio-level visualization. It reads the real output level from the playback worklet, not the fake sine used with `speechSynthesis`.
- **End:** "bye", idle timeout, or the stop-call button. The card line disappears and the call is saved as a normal thread.

## 8. Phased rollout

Each task is sized so one coding agent can take it (S is under 150 lines, M is 150-500, L is more).

### Phase 1: voice in, text out (replace the 1.45 s silence timer and batch Whisper)

| # | Task | Files | Size | Done when |
|---|---|---|---|---|
| 1.1 | `VoiceProvider` trait and xAI realtime client, text-out only, with events and reconnect | new `crates/tm-daemon/src/voice_live.rs`, `lib.rs` | M | Unit tests on a mock socket; session opens, streams audio, returns interim and final transcripts. |
| 1.2 | `GET /api/voice/live` WebSocket route and a settings flag; key lookup with `lookup_api_key`; `/api/voice/status` reports `live: true/false` | `api.rs`, `api/ops.rs`, `voice.rs` | S | Route refuses without key; status shows provider. |
| 1.3 | `web/src/voiceLive.ts`: AudioWorklet capture to 24 kHz PCM, push-to-talk and hands-free, streaming interim captions | new file, small edits to `voice.ts` | M | Interim text appears while speaking; falls back to `VoiceController` on failure. |
| 1.4 | Route utterances while a job runs: one shared "ask or steer or send" function used by both the composer and voice | `AssistantWorkspace.tsx` | S | Voice "progress?" mid-run answers in chat and does not start a new session; unit test. |
| 1.5 | Transcript turns plus `Voice: listening` line in `BotJobCard`; Orb uses the live path | `BotJobCard.tsx`, `Orb.tsx`, `styles.css` | S | e2e: speak a stubbed utterance, see a turn and the status line. |
| 1.6 | Latency telemetry and Settings voice section | `voice_live.rs`, `Settings.tsx` | S | p50/p95 shown. |

Exit criteria: speaking replaces typing for ask, steer, start and stop; replies still use today's read-aloud TTS; measured end-of-speech to transcript under 400 ms median.

### Phase 2: full duplex voice

| # | Task | Files | Size | Done when |
|---|---|---|---|---|
| 2.1 | Audio out: stream `output_audio.delta` into a playback worklet with a jitter buffer; real output level for the Orb | `voiceLive.ts`, `Orb.tsx` | M | First audio plays before the response ends. |
| 2.2 | Barge-in: local VAD cut, provider cancel, transcript truncation, echo guard | `voiceLive.ts`, `voice_live.rs` | M | Test with a recorded interruption: playback stops in under 150 ms, no self-interrupt on speaker bleed. |
| 2.3 | Tool bridge: the seven tools above, with the stop-confirmation and secret rules | `voice_live.rs`, `computer_team.rs` calls | L | Integration tests drive ask, steer, stop, handoff, start through a mock provider; a secret handoff is refused by voice. |
| 2.4 | Job to voice: subscribe to the job stream; speak blocked, handoff, done and failed events; rate-limited milestone narration setting | `voice_live.rs` | M | A handoff is spoken once and does not interrupt the user mid-sentence. |
| 2.5 | Context: static instructions from bot, memory and `.flow/meta.json`; `flow_lookup`; symbol grounding ported to Rust | `voice_live.rs`, `crates/tm-flow` use, new `voice_ground.rs` | M | "open the daemon bot jobs file" resolves to `bot_jobs.rs`. |
| 2.6 | Desktop global hotkey and Orb call controls | `desktop/src-tauri/src/main.rs`, `Orb.tsx` | S | Hotkey starts and ends a call when the app is in the background. |
| 2.7 | Second provider (Gemini Live) behind the trait, chosen in Settings; side-by-side latency report | `voice_live.rs` | M | Same tool tests pass on both. |

Exit criteria: a full call where the user can interrupt the bot, ask for progress, steer, and get a spoken hand-off, with measured p50 time-to-first-audio under 700 ms and a target of 500 ms.

### Later (not scheduled)

- Optional local wake word.
- Local provider (Unmute) if someone needs fully offline voice.
- Voice for meetings: reuse the live session in `meet.rs` instead of its separate `meet_speak` pipeline.

## 9. Risks

- **Cost and idle billing.** Per-minute billing; gate the mic stream on VAD or push-to-talk, close idle sockets, and show minutes used in Settings.
- **Voice model gets tool calls wrong.** Keep the tool set small, make stop need confirmation, and log every tool call to the job's milestones.
- **Prompt injection through spoken or job text.** Job output and web content go to the voice model only as quoted data. Tools that act (`start_task`, `job_steer`, `job_stop`) must come from the user's own transcript, not job text.
- **Privacy.** Audio goes to the provider. Make this explicit in Settings, keep the local path as the default when no key is set, and never store raw audio.
- **Provider drift.** Event names and limits differ by vendor; the trait plus a mock provider test suite keeps changes local.

## Sources

- xAI Voice Agent API docs: https://docs.x.ai/developers/model-capabilities/audio/voice-agent and https://docs.x.ai/developers/models/voice-agent-api
- xAI Voice product page (pricing, 412 ms demo): https://grok.com/product/api/voice
- xAI text-to-speech and speech tags: https://docs.x.ai/developers/model-capabilities/audio/text-to-speech
- Gemini 4 Live release (Dec 2026): https://www.marktechpost.com/2026/12/09/google-gemini-4-live-and-live-translate-release/
- Gemini Live API capabilities: https://ai.google.dev/gemini-api/docs/live-api/capabilities
- Gemini 3.8 Live guide (barge-in, async tools): https://docs.cloud.google.com/gemini-enterprise-agent-platform/models/guides/gemini-3-8-live
- OpenAI Realtime pricing: https://ravoid.com/blog/openai-realtime-api-pricing/ and https://www.forasoft.com/blog/article/openai-realtime-api-pricing
- OpenAI Realtime in production (latency and benchmark notes): https://rtcleague.com/blogs/openai-realtime-api-production-voice-agents
- Deepgram Voice Agent: https://deepgram.com/product/voice-agents and https://deepgram.com/pricing
- ElevenLabs pricing and Agents: https://cozzo.io/guides/elevenlabs-agents-pricing and https://cozzo.io/guides/elevenlabs-api-pricing
- Kyutai Unmute: https://github.com/kyutai-labs/unmute
- Open real-time speech models compared (Moshi and others): https://blogllm.com/p/open-real-time-speech-models-compared
- Sesame CSM and VoxCPM2: https://www.orcarouter.ai/blog/sesame-preview-vs-voxcpm2
- Local voice agents (Kokoro, Whisper, openWakeWord on CPU): https://www.collegica.org/ai/voice-agents/

Latency and price figures are vendor claims or third-party blog posts read on Dec 10 2026. Re-measure on our own network in task 1.6 before committing to a provider.

# Voice assistant plan: free, local voice

Status: plan, Dec 10 2026. Branch `feat/bots-background`. Nothing here is built yet. This replaces the Grok Voice Agent API plan from 67b20cd.

Updated Dec 10 2026 with Naren's decisions: the phone reaches the laptop over the local Wi-Fi network only (LAN discovery or pairing), and when the laptop is unreachable or the phone cannot run a stage the fallback is the cloud provider path. See "Connection and fallbacks" in section 3.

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
| Mobile | `mobile/src/voice/steering.ts`, `mobile/src/voice/symbolGrounding.ts`, `mobile/src/screens/RunsScreen.tsx`, `RunDetailScreen.tsx` | Expo app (SDK 53). Hold-to-speak records with `expo-av`, uploads audio to the daemon (or the Supabase `voice.transcribe` relay), then `groundVoiceTranscript` snaps words to repo paths from `/api/files`. `TaskmasterClient` uses a Tier 1 direct path on the local Wi-Fi (LAN) network, with relay fallbacks. |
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
- **Phone to laptop:** text only, over the local Wi-Fi (LAN) network (Tier 1 direct path in `mobile/src/transport/client.ts`). Audio normally never leaves the phone.
- **Symbol grounding on both STT paths:** the transcript is matched against project and file names and commands before it reaches the bot, so "bot jobs R S" becomes `bot_jobs.rs`. The phone uses `mobile/src/voice/symbolGrounding.ts`; the laptop gets the same matching as a daemon pass (port to Rust, or run the TS logic in the web client before sending).

```
PHONE (Pixel 9a)                              LAPTOP
mic ─▶ Silero VAD ─▶ Zipformer (streaming)     mic ─▶ Silero VAD ─▶ faster-whisper (GPU)
          │                                            │
          ▼                                            ▼
   grounding ──── text only, local Wi-Fi ────▶   grounding
                                               │ route: new task / ask / steer / stop
                                               ▼
                                   bot + job loop (any LLM)
                                               │ reply text, milestones, hand-offs
          ┌──────── text only, local Wi-Fi ◀─────┘
          ▼                                            ▼
   Kokoro on phone ─▶ speaker               Kokoro on laptop ─▶ speaker (desktop, Orb)
```

### Connection and fallbacks (decided Dec 10 2026)

- **Link:** the phone reaches the laptop only on the local Wi-Fi network. The laptop is found by LAN discovery or by pairing; there is no VPN and no public tunnel.
- **Pairing and auth:** the existing pairing flow is reused. The laptop shows a short one-time pairing code or a QR code, the phone exchanges it for a device bearer token (`POST /api/pairing` to create, `POST /api/pair` to exchange, in `crates/tm-daemon/src/api.rs`; `pairWithCode` in `mobile/src/transport/client.ts`), and every later request carries that token. The token is revocable from the laptop. Only paired devices are accepted, and the laptop's LAN listener should stay bound to the local network, not exposed to the internet. Transport on a home network is plain HTTP today; adding local TLS or a token-protected challenge is a follow-up if Naren wants it.
- **Two fallbacks, both to the cloud provider path (the existing provider STT, TTS and LLM through the daemon, or the Supabase relay from the phone):**
  1. **Laptop unreachable** (phone on mobile data or another network, laptop off): the phone falls back to the cloud provider path. The phone still does STT and TTS on device if it can, and sends text to the provider-backed bot and job loop through the relay. If neither path is reachable, it transcribes and shows the text and says it is offline.
  2. **The phone cannot run a stage** (STT or TTS no-go in Phase 0, model not downloaded, or it throttles): that stage falls back to the cloud provider path. If the phone's STT cannot run, the audio goes to the provider STT (through the daemon or the relay). If the phone's TTS cannot run, the reply is spoken with the provider TTS. When the laptop is on the same Wi-Fi, the phone first tries the laptop's local speech service for that stage, and only then the cloud provider.
- **Cost of a fallback:** the local design is free, but the provider path uses the configured cloud providers and can cost money. Fallbacks are automatic only if Naren leaves them enabled; a setting shows when one was used (plain text, for example `Voice: cloud fallback`).

### Integration points to build

- **Phone native module.** sherpa-onnx ships an Android AAR with a Kotlin API for streaming ASR, VAD and Kokoro TTS. The Expo app has no native module yet (no `modules/` or `android/` directory is committed), so this needs a local Expo module and a dev build (`expo prebuild`), not Expo Go. Models are downloaded once into app storage and are not bundled in the APK.
- **Laptop speech service.** A small resident process (Python, faster-whisper plus Kokoro) that the daemon starts on demand and talks to over a local socket, so models stay loaded. `voice.rs` becomes the launcher and health check instead of a per-request CLI spawn. New daemon routes for local transcription of desktop/Orb utterances and for local TTS audio, alongside the existing cloud routes, which stay as a manual opt-in only.
- **Desktop and Orb** (`web/src/voice.ts`, `AssistantWorkspace.tsx`, `Orb.tsx`): capture 16 kHz PCM in an AudioWorklet, send it to the laptop speech service, play back Kokoro audio as it streams.
- **Mobile text client** (`mobile/src/transport/client.ts`): add methods for the bot session routes above, direct over local Wi-Fi after pairing. The existing relay fallback is used only when the laptop is unreachable (see Connection and fallbacks).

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

Secrets, passwords and 2FA codes are never taken by voice. For a `needs_human` hand-off in a secret category the bot says "I've put it on your screen".

## 4. Latency budget

From the moment the user stops speaking to the first audio of the reply. Targets, to be measured in Phase 0 and Phase 1.

| Stage | Phone | Laptop (desktop / Orb) |
|---|---|---|
| Endpointing (Silero silence after speech) | 250–400 ms | 250–400 ms |
| STT final result | 50–150 ms (streaming, mostly decoded already) | 100–250 ms (faster-whisper int8, short utterance) |
| Grounding | < 10 ms | < 10 ms |
| Text to laptop and reply text back (local Wi-Fi direct) | 5–30 ms | 0 |
| Brain: short spoken answer, first sentence | 200–500 ms | 200–500 ms |
| Kokoro time to first audio | 100–300 ms | 30–100 ms |
| **Total** | **about 0.6–1.4 s** | **about 0.6–1.3 s** |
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
| 2.3 | Text client for bot sessions: start, ask, steer, cancel, SSE events, over local Wi-Fi after pairing, with the relay fallback when the laptop is unreachable | `mobile/src/transport/client.ts` | M |
| 2.4 | Speak replies and job events on the phone with Kokoro | new module, screens | M |

Exit: phone to laptop conversation on local Wi-Fi where only text crosses the network, and the provider fallback works when the laptop is unreachable.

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
| Local Wi-Fi link, LAN discovery and pairing | Built into Taskmaster (`/api/pair`, `/api/pairing`) | Free |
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
- **Laptop GPU memory.** faster-whisper int8 plus Kokoro should fit in 8 GB next to normal desktop use; if not, use `small.en` or run Kokoro on CPU.

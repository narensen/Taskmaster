# Taskmaster Mobile Companion (`mobile/`)

Expo / React Native (TypeScript) companion app for steering Taskmaster runs from iOS and Android across both your laptop and an always-on Oracle Cloud Always-Free ARM64 VM.

## Pair by QR

On a computer with the relay connected, open **Connect → Pair a cloud phone → Create pairing QR**. In Taskmaster Mobile, tap **Scan QR code**, allow the camera and point it at your own computer. The app signs in and claims the one-time code automatically. Keep the QR private. If the offer expires, create a new one.

For direct access, scan a reachable HTTPS device link from **Pair a device**. Android blocks plain HTTP except on loopback, where a USB tunnel is needed to reach a computer. To save both routes in one scan, enter the computer’s reachable HTTPS origin when creating the Cloud relay QR. Tap the computer name at the top of Bots to switch routes or pair another computer. Projects are under Projects & devices. Finished conversations remain in History.

Android bundles the phone web UI from `web/cloud` during Metro startup. Install dependencies with `npm ci --prefix web` and `npm ci --prefix mobile` before building.

## Computer

Open **Computer** to see requests under **Waiting for you**. Tap **Open session** to jump to the exact conversation, even if that bot has a newer chat. Use the choices on the request or reply in its own field. If a different request appears, check the new prompt before answering. **Message Taskmaster** sends a message to Taskmaster. If the computer needs a secret, enter it there. The phone hides the preview and remote input until the secret request clears.

**Show diagnostics** lists screen capture and input support. On Wayland, grant cursor permission on the computer. Select the display, enable **Allow Remote Interaction**, then select **Share**. When a virtual desktop is available, select **Use virtual**. Otherwise, follow the setup hint on the computer.

In **Live view**, tap **Refresh view** for one image. With automatic refresh on, the foreground screen checks the image every four seconds and status every twelve seconds. A desktop image expires for input after six seconds. Refresh and check the result before sending another action, especially if the connection dropped. Chrome tab previews cannot send desktop input.

## Watch and guide a bot

Open a bot chat and tap the monitor icon. The viewer requests a desktop image, then checks for changes two seconds after each response. On a direct connection, **Live stream** delivers up to five compressed frames per second. It skips unchanged images and renews authorization every five seconds. If the stream is unavailable, the viewer falls back to snapshots. Closing the viewer or hiding the chat page stops the checks. The viewer shows the desktop, so private windows may be visible. Use the chat composer to guide a running bot.

While a bot is running, select **Request control**. The request expires after 60 seconds. You can cancel it while waiting. At the next supported Taskmaster desktop or browser tool call, the bot pauses and skips the pending action. Wait for the handoff before interacting. Actions already underway, external tools and other sessions can continue.

When the bot waits for help, streaming pauses for snapshot-based control. Select **Send one click** and tap the target on the image. Check the result before sending another click. For blocked steps without a required choice, use the scroll and keyboard controls. On a direct connection you can type one short line into the focused window. Check the target first and never send secrets. Typing does not press Enter. The bot waits for a response for up to 15 minutes. For a blocked step with no required choice, use **Return control to bot** after completing the step. Enter secrets on the computer. Secret prompts do not offer remote clicks.

Update the phone and daemon together. Older phones omit the intervention and click IDs required by the new daemon. Older daemons ignore those IDs. The updated daemon checks the current intervention, rejects requests more than eight seconds from its clock, and remembers recent click IDs in memory. If a click expires, check both device clocks and wait for a fresh image.

## Architecture

- **3-Tier Smart Auto-Connect (`src/transport/client.ts`):**
  1. **Tier 1 · Direct LAN / Tailscale (`<25ms`):** Concurrently probes LAN & Tailscale (`100.64.0.0/10` / `*.ts.net`) `/api/health`, then connects over direct HTTP + incremental SSE with `X-Taskmaster-Project` multi-project scoping.
     - **Own road, from any network:** turn on **Settings → Devices → Reach this computer from anywhere** on the computer, then scan a new link once. The phone finds the computer by its key (iroh): straight on the same Wi-Fi, straight or through a relay that can't read it from far away. Requests reach it through a door on the phone, `127.0.0.1` (`Roads.kt`, `src/transport/road.ts`). A phone paired over LAN or Tailscale learns this road by itself.
  2. **Tier 2 · Supabase Realtime:** Subscribes to live `tm_runs` / `tm_interactions` updates over Phoenix WebSockets when away from LAN/Tailscale.
  3. **Tier 3 · Durable Cloud Command Queue:** Dispatches actions (`run.create`, `run.approve`, `run.note`, `approval.decide`, `files.tree`, `files.read`, `run.diff`, `preview.*`, `voice.transcribe`) through `tm_commands` with per-command `project` scoping.
- **Laptop ↔ Oracle ARM64 VM Switcher (`src/store/machines.ts`, `src/screens/MachinesScreen.tsx`):**
  - Parses `taskmaster://pair#...`, `http://<host>/pair#code=...`, and Oracle VM JSON QR payloads.
  - Detects when a paired laptop drops offline (lid closed) while an Oracle ARM64 VM is online and offers 1-tap handoff.
- **Actionable Lock-Screen Notifications & Progress (`src/native/notifications.ts`):**
  - Registers Approve / Deny and Retry / Stop lock-screen categories (`expo-notifications`) plus ongoing run progress status.
- **Repo-Aware Push-to-Talk Voice Steering (`src/voice/steering.ts`):**
  - Indexes `/api/files` symbol stems and grounds transcribed speech from `/api/computer/voice/transcribe` (or Supabase `voice.transcribe`) with matched repository file references.
- **Card-Based `.flow` Diff Review (`src/components/DiffCardView.tsx`):**
  - Partitions unified diffs into layer-ordered thumb-friendly cards (`Contracts → Core → UI → Tests → Config`) with security/dependency risk tags and 1-tap hunk steering.
- **Live Preview + Touch Design Mode (`src/screens/PreviewScreen.tsx`, `src/components/PreviewDesignBridge.ts`):**
  - Loads `/api/runs/{id}/preview/proxy` inside `WebView` and injects a touch-to-select DOM inspector that sends exact selector + bounding-box feedback directly to the run.

## Running Locally

```bash
cd mobile
npm install
npx expo start
```

## Typechecking & Pure Logic Tests

```bash
# With mobile/node_modules installed:
cd mobile && npm run typecheck

# Pure logic smoke suite (Node 24+, zero external deps):
cd mobile && npm run test:logic
```

## Updates from your own computer

`scripts/android.sh` builds the Android app, signs it with a key it makes once in `~/.config/taskmaster-phone-key`, and offers it to the phones paired with this computer. Keep a copy of that folder: without the key, phones have to install the app by hand again, and whoever has it can update them. It never goes into the repository.

- **Screens** (`web/cloud`). `scripts/install.sh` builds and signs them on every install. The phone fetches them over a direct road, checks them against the key that signed the app, and shows them the next time it is opened. A page that was started twice and never came up is dropped for the one inside the app.
- **The app** (`App.tsx`, `src`, `modules`, permissions). Raise `version` and `versionCode` in `app.json` and run `scripts/android.sh`. Phones fetch it over any network, mobile data included, and show **Install**. After the first such update, Android 12 and newer can put the next ones in place while the app is in the background.
- **When a page needs a newer app.** A page that calls something `PhoneShell.tsx` did not offer before must raise `level` in `shell-level.json`. Older apps then leave it alone until they are updated.

## Google Play

`scripts/play.sh` builds the bundle for Google Play and uploads nothing. It takes `src/play` of the voice module instead of `src/own`, so it has no updater, no install permission and no calendar. It targets Android 16, draws to the edges, and is signed with an upload key of its own in `~/.config/taskmaster-play-key`. `docs/play-store.md` holds what the store asks for.

**Look around first** on the first screen opens sample bots without a computer (`src/transport/demo.ts`). Google's reviewers use it.

## Notifications

`NoticeService.kt` is a foreground service (`remoteMessaging`) that asks each paired computer `GET /api/phone/notes?after=&wait=` over the phone's own road, LAN or Tailscale. It holds the request open while the computer says `busy` or the phone charges, asks every minute and a half otherwise, and is woken by an alarm about every ten minutes in deep sleep. It starts again after a restart of the phone and after an update. Whom to follow, with the tokens, is kept encrypted with a key of the Android Keystore. A computer paired only through the cloud cannot be followed. `src/notices.ts` holds the settings the page shows.

## Calls

Off until **Bots may call me** is switched on under Notifications. A note whose `call` is set then rings (`PhoneCall.kt`, `CallActivity.kt`) instead of showing a banner. The phone plays its own ringtone for 35 seconds and leaves a missed call after that. It does not ring during another call or for a note older than three minutes, and a question does not ring while the app is open. A call the person asked for does. The phone says with `calls=on|off` whether it rings, and `notify_me` passes that on to the bot.

Two sides share a call (`crates/tm-daemon/src/api/calls.rs`). The talker is the small local model on the paired computer: it has no tools and answers in under a second. The worker is the bot itself: whatever the person asks for goes to it in their own words, on the engine it already uses, and it gets on with it while the talk goes on.

Each thing said goes to `POST /api/phone/call`, which turns it into text with Cohere Transcribe and answers with the next sentence. A second request (`listen: true`) waits for the worker, so a result or a question of its own is spoken in the same call, as soon as nobody is in the middle of a sentence. While the worker is busy the call stays up through about three minutes of silence. Without the small model everything that was asked for goes to the worker, and it answers a little later.

A choice settles a question, and free words do where a free answer was wanted. An approval needs a clear yes or no. A payment, a sign-in, a secret or a blocked step is told and never settled there. The phone can be locked, so whoever picks up can answer.

Talk is the same call, started by the person (`Calls.talk`): the same screen, the same voice, and it goes on with the screen off. Its session is `talk:<n>` with the bot's id, the loudspeaker is on unless a headset is plugged in, and it says goodbye by itself after a while of silence. Only a computer too old to know this, or one that cannot be reached, gets the older in-app Talk (`DeskVoice.kt`).

A lost connection shows "Reconnecting" and the same sentence is sent again with the same number (`n`), so nothing is done twice. An alarm or a timer asked for in a call is set on the phone itself (`clock`).

The phone tells the computer what became of a ring (`rang=<id>:rings|busy|late|off`), and `notify_me` waits up to twelve seconds for that, so a bot never says it rings when it doesn't.

## Installing by scanning

`GET /get` on the computer is a small page for a phone without the app (`crates/tm-daemon/src/get.html`). It hands out the APK that `scripts/android.sh` left in `~/.local/share/taskmaster/phone`, then opens the installed app with `taskmaster://pair#…`. Page and APK need no sign-in, because a new phone has no token yet; pairing still takes the one-time code, which stays behind the `#` and is never sent with a request. The app asks for one tap on Connect, so a link on some website cannot pair a phone by itself.

## Notifications

A notification shows what the bot said: the outcome on the first line, the rest with its lists when it is opened (`notify::phone_text`). The task is beside the app's name. A locked phone that hides private content shows only who has news. The small icon is `tm_note.xml`; the round picture is the bot's head and shoulders (`Faces.round`).

## Setting up

On opening, the app asks one after the other for whatever is missing: notifications, microphone, ringing on the locked screen, running with the battery saver on, and the maker's own autostart page where there is one (`Setup.tsx`, `setupSteps` in `noticeLogic.ts`, `Background.kt`). What was put off is asked again after 20 hours. With calls on and the battery exempt, the phone wakes every three minutes to look for a call when Android has cut the line, else every ten.

## Production updates and bot alerts

The initial install requires a signed Android or iOS build. Expo Go is insufficient for testing remote notifications. Use the same Expo project for the builds and the release workflow.

1. Create or select the Taskmaster Mobile project in Expo. Set `EXPO_PROJECT_ID` to its UUID locally, in the EAS production environment and as a GitHub Actions repository variable. Store an Expo access token as the Actions secret `EXPO_TOKEN`.
2. Configure FCM v1 credentials for Android and APNs credentials for iOS in EAS. Set the Android Firebase configuration as an EAS file variable named `GOOGLE_SERVICES_JSON`. The application ID on both platforms is `dev.taskmaster.mobile`.
3. From `mobile/`, run `npm ci --legacy-peer-deps`, then `npx eas-cli@16.28.0 build --profile production --platform all` with an authenticated Expo account. Distribute the signed builds through Google Play and TestFlight or the App Store.
4. A published v* release runs the mobile-update job when the project variable is present. Installed production apps check on launch and normally use the downloaded JavaScript and assets on the next launch. Keep the app version unchanged for compatible updates. For native code, permissions or SDK changes, bump the version in app.json and distribute new signed builds. Older runtimes stay on their compatible update.

Keep the updated daemon running, pair the phone, then select **Bots → Alerts → Turn on**. Use **Turn off** before removing a computer. Push registration is separate from pairing. Expo receives the device token and alert text, including T3 thread titles. Check delivery with the phone locked by completing a background bot task, then a T3 run. The daemon checks the latest 50 threads on the connected T3 instance every 15 seconds while notifications are configured. The first successful check establishes a baseline. Runs finished before that check or outside this window may be missed.

## Pixel Assistant

Android runtime 2.3.0 adds a native speech module and needs a new install. Open **Use Assistant on this phone** before pairing, or **Bots → Assistant** after pairing. Type a request or tap **Go live**. Android needs microphone access and an offline recognition and text-to-speech voice for the device language. Headphones help avoid speaker echo. End the session with **End live** or leave the screen.

- **Set an alarm for 7 AM** and **Start a 5 minute timer** open Android Clock. Confirm the time there. **Next alarm** reads Android's next scheduled alarm.
- **Remind me tomorrow at 10 AM to call Sam** and **Remind me in 20 minutes to stretch** schedule local notifications. Allow notifications and check **My reminders**. Remove an entry with **Remove**. Android can delay notifications during sleep. Use Clock for time-critical alarms.
- **My day** asks for read access to the calendar and lists up to eight events in the next 24 hours, the next alarm and three reminders. These lookups run on the phone.
- **How is my run going?** uses the paired daemon and a local Ollama model. Install a small chat model such as llama3.2:3b. The assistant can read saved preferences, recent work in the selected bot, run summaries, pending approval count and recent conversation turns. Mention T3 or threads to include the five most recent T3 thread statuses. This endpoint cannot invoke tools or approve jobs.
- **Share my day with the model** adds event titles, times, alarms and reminders to general questions during this session. Closing the assistant clears conversation history and sharing. When paired via Supabase, text and context travel through the relay. The daemon clears the command payload after processing. Replies can remain in command results. Avoid speaking credentials.

Without a computer that has Cohere Transcribe, Live uses Android's on-device recognizer while offline speech plays. A recognized interruption stops playback and supersedes pending replies. The model generates a reply after the final transcript arrives. Recognition restarts between utterances, so gaps and echo are possible. Test speech overlap on the physical phone with and without headphones. Voice control runs only in the foreground.

## PersonaPlex on a Pixel

In Android 2.7.0, tap **Bots → PersonaPlex** to start a call on the selected direct or Supabase route. The directory uses the same cloud workspace snapshot as the web companion and shows a warning when the last sync is stale. Open a bot to resume active work or start a new conversation. This separate voice-only mode sends live microphone audio to a paired Linux computer. It uses the NATF0 stock voice, cannot call tools and does not receive your calendar or Taskmaster history. Use **Go live** for context, reminders and commands. Calls continue with the screen locked. Allow notifications to see the ongoing microphone indicator and End call action. Closing the call screen, removing the app from Recents or reaching the one-hour limit ends the call. **End call and open Assistant** switches modes without transferring any transcript. Use headphones to limit echo.

Android 2.5.0 requires a new APK and an updated daemon and worker. Calls use 32 kbps constant-rate Opus in each direction. Four 20 ms packets share one 80 ms WebSocket message (320 bytes). Audio payload totals 28.8 MB per hour before network overhead. Older clients can still request raw PCM by omitting the codec header. The new app waits for explicit Opus acknowledgement before opening the microphone.

Android builds fetch checksum-pinned libopus 1.6.1 through CMake 3.22.1. The Linux worker links the system libopus and the installer caches the pinned headers.

### Laptop setup

The worker uses the [moshi.cpp v0.8.0-beta runtime](https://github.com/Codes4Fun/moshi.cpp/releases/tag/v0.8.0-beta), the [Codes4Fun Q4_K conversion](https://huggingface.co/Codes4Fun/personaplex-7b-v1-q4_k-GGUF), and the [NVIDIA PersonaPlex weights and license](https://huggingface.co/nvidia/personaplex-7b-v1). It needs Linux x86-64, a compatible NVIDIA driver, approximately 6 GiB of free GPU memory, 6 GB of disk space, Git, curl, g++, xz, libopus0 and libsonic0. Taskmaster checks for 6 GiB free on the first GPU with `nvidia-smi` before starting the worker. Let cached models unload before connecting. Starting a Taskmaster fast local Ollama chat ends the call to free GPU memory. Other programs can still allocate GPU memory during a call. The conversation worker exits after each call. After an Opus call exchanges audio, a separate fresh worker can wait for a reconnect for up to 45 seconds. Local chat still takes priority.

For faster first calls, tap the computer name and enable **PersonaPlex fast start**. This asks the computer to prepare a worker when you open or foreground the app, without opening the microphone. Preparation uses the same GPU memory as calling. The switch defaults off. A cold call still loads the model if you call before preparation finishes or after standby expires. Use `TM_VOICE_OPUS=1 TM_VOICE_PREPARE=1 TM_VOICE_RECONNECT=1 node scripts/personaplex/check.cjs` to check startup after a 14-second preparation window and reconnect locally.

Run from the project root:

```sh
scripts/personaplex/install.sh
cargo build --locked -p tm-daemon --bin tm-daemon
```

For a directly paired HTTPS daemon, forward WebSocket upgrades at `/api/voice/duplex` and preserve the bearer authorization and `X-Taskmaster-Audio: opus-v1` headers. For Cloud relay, enable Supabase Realtime Broadcast and keep the paired computer awake. See the [phone web guide](../web/cloud/README.md). For the USB preview, install the ARM64 preview APK, connect one authorized USB debugging device and run `scripts/personaplex/pixel-preview.sh`. This starts a separate loopback daemon with an empty project and forwards port 18737. Pair with `http://127.0.0.1:18737` and the code from the terminal. Keep the terminal open during calls. Ctrl+C stops the preview and removes the port forward.

### Verify the audio path

After installing mobile dependencies, run `TM_VOICE_OPUS=1 node scripts/personaplex/check.cjs` from the project root. It creates a temporary paired daemon, checks access and exclusivity, then runs 250 frames as quickly as possible. Set `TM_VOICE_PACED=1` for a 60-second test at phone cadence. Optionally supply input and output paths for raw 24 kHz signed 16-bit mono PCM. No microphone is used. Omit `TM_VOICE_OPUS` to test older PCM clients.

The laptop profile adjusts pitch-preserving time stretching to the measured GPU processing time. The speed factor ranges from 1.15 to 1.95. Incoming speech sounds faster to the model and its replies sound slower to you. Set `TM_PERSONAPLEX_NATIVE_RATE=1` on a faster host to disable stretching. The phone stops when more than six audio packets would be outstanding. Test interruptions on the device before relying on call quality.

# Bots, clients and install

User-facing surfaces of Taskmaster: assistant bots, Inbox, watches, connectors, voice, devices, themes, install options and the full CLI. The engineering overview is in the [README](../README.md) and [ARCHITECTURE.md](ARCHITECTURE.md).

<p align="center">
  <img src="../.github/readme/hero.gif" width="100%" alt="Animated banner: orbital rings circle the Taskmaster emblem while a typed line cycles through chat, voice, feed watches, draft review and coding runs" />
</p>

## Local-first by default

<img src="../.github/readme/local-first.svg" width="100%" alt="Diagram: desktop, phone, voice and Orb talk to the Taskmaster daemon on your machine. Everyday chat stays local on Ollama, preferring Llama 3.2 3B, and streams back token by token. Heavy work routes to Claude Code, Codex, Grok Build, OpenCode, OpenRouter, or T3 Code over MCP." />

Bots are provider-independent for conversation. They keep the same personality, memory, skills, and permissions whether a message is answered locally or sent to a cloud model.

| Route | What happens |
| --- | --- |
| **Local chat brain** | Everyday chat that needs no tools runs through Ollama on your PC. Taskmaster prefers **Llama 3.2 3B**, falls back to installed compact models, and lets you pin any installed Ollama model in Settings. |
| **Live streaming everywhere** | Replies stream live as they generate on the desktop app and on paired phones through the relay. Updates are batched so a long answer does not flood the phone or hit the database per token. |
| **Heavy work escalates** | Coding, attachments, tools, live data, T3 Code, and workspace tasks route to your selected provider or T3 MCP instead of the local model. |
| **You choose the fallback** | **Settings → Computer → Computer & Routines → Bot conversations** offers **Local chat only**, **Local first, allow provider fallback**, or **Always use provider**. With local-only on, a missing model fails plainly and never silently calls a provider. |

> The PC running the model stays awake and connected; the phone is the chat surface. What you say on the phone goes to your paired computer to be written down.

---

## How a bot works with you

<table>
  <tr>
    <td align="center"><strong>1 · Ask</strong><br /><sub>chat, voice, or phone</sub></td>
    <td align="center">→</td>
    <td align="center"><strong>2 · Work</strong><br /><sub>background job, connectors, watches, coding runs</sub></td>
    <td align="center">→</td>
    <td align="center"><strong>3 · Draft</strong><br /><sub>anything outbound waits</sub></td>
    <td align="center">→</td>
    <td align="center"><strong>4 · Approve</strong><br /><sub>you review it in Inbox</sub></td>
    <td align="center">→</td>
    <td align="center"><strong>5 · Done</strong><br /><sub>sent as reviewed, or a private page</sub></td>
  </tr>
</table>

| Step | What happens |
| --- | --- |
| **Ask** | Message a bot in chat or by voice. Longer work runs as a background job with milestones, and you can ask how it is going, steer it, or stop it while it runs. |
| **Watch** | Give a bot a schedule, a file change, or a feed watch. It scans while you are away and stays quiet when nothing is new. |
| **Draft** | Anything that sends, posts, or writes outward becomes a draft first. |
| **Approve** | Drafts, questions, and routine offers collect in **Inbox**. Nothing outbound goes out until you approve the exact content you reviewed. |

---

## Bots

<table>
  <tr>
    <td width="74%"><img src="../.github/readme/bots-desktop.png" alt="The Bots directory on desktop: the Taskmaster assistant featured above Archivist, Operator, and Scout in Obsidian dark theme" /></td>
    <td width="26%"><img src="../.github/readme/bots-phone.png" alt="The Bots directory at phone width with bottom navigation for Bots, Routines, Inbox, Devices, and Search" /></td>
  </tr>
</table>

<p align="center"><sub>The Bots directory on desktop and at phone width, in Obsidian dark theme.</sub></p>

- **A default assistant.** The built-in Taskmaster bot always exists and cannot be deleted. Other bots are optional, and each bot has its own chat, greeting, editable welcome prompts, instructions, skills, and avatar.
- **Describe a new bot.** Write what it should watch, which tools it uses, and how it should help, or set it up manually. Bot names are unique, and bots stay linked by a stable ID when you rename them.
- **Progress while it runs.** Running bot jobs show their milestones, and **Check progress** asks for a live status update without interrupting the worker or clearing your draft. **Steer** and **Stop** stay separate actions.
- **One memory, shared.** User memory keeps facts, preferences, and recurring habits across bots, workspaces, and sessions. Secrets are never stored there.
- **Results as private pages.** Longer results can land as private, local markdown pages with citations instead of a wall of chat.
- **Hand-offs.** When a bot meets a login, 2FA, a CAPTCHA, a payment form, or a secret field, it pauses and asks you to finish that step.
- **Computer access is a capability, not the product.** It stays off until you turn on **Local computer use** in Settings. Then a bot can work on **My Screen** or inside an isolated `Xvfb` **Virtual Computer**, and **Stop** is always available.

---

## Themes

Three themes — **Dark**, **Light**, and **White Gold** — plus a dark-mode surface choice. Dark uses near-black **Obsidian** surfaces, white ink, and red accents; **Soft Slate** swaps Obsidian for a softer charcoal. White Gold is warm white traced with fine metallic gold seams.

<table>
  <tr>
    <td width="50%"><img src="../.github/readme/chat-obsidian.png" alt="The bot chat welcome screen in Dark theme with Obsidian surfaces, white ink, and red accents" /></td>
    <td width="50%"><img src="../.github/readme/chat-white-gold.png" alt="The bot chat welcome screen in White Gold theme with warm white surfaces and fine gold seams" /></td>
  </tr>
  <tr>
    <td align="center"><strong>Dark · Obsidian</strong> · <sub>near-black surfaces, white ink, red accents</sub></td>
    <td align="center"><strong>White Gold</strong> · <sub>warm white surfaces traced with fine metallic gold seams</sub></td>
  </tr>
</table>

Pick a theme from the top bar or under **Settings → Appearance**; the choice persists per browser.

---

## Drafts and Inbox

**Inbox** collects what needs a decision: run approvals, bot questions, draft reviews, and recent watch scans, including quiet scans that found nothing new.

- A draft shows the exact text and where it will go, with **Send**, **Edit**, and **Discard**.
- Sending compares the full reviewed payload with the stored draft, so what goes out is what you approved.
- Tool calls are classified as read-only or outbound. Custom connector tools count as outbound until you mark them read-only, and a changed tool schema resets that decision.
- By default, voice can create, read back, and edit a draft but not send it.

<p align="center">
  <img src="../.github/readme/draft-review.png" width="900" alt="Review draft in Inbox: a mail reply draft with Send, Edit, and Discard" />
</p>

---

## Routines and watches

**Routines** holds scheduled work, triggers, file changes, and feed watches, with saved work first.

- **Sources:** RSS, Atom, JSON Feed, ordinary HTML pages, and read-only tools on connectors a bot is granted.
- **Filtering before any model call:** a watch drops items it has already seen, groups posts about the same story, and scores what is left. When nothing survives, the scan ends quietly with no model call.
- **Alerts and digests:** bigger items arrive as an alert with a draft. Smaller keepers wait for a digest time. Quiet hours hold delivery.
- **History:** every scan is recorded, including what was checked and what was new, and paused watches can be resumed.

<p align="center">
  <img src="../.github/readme/routines.png" width="900" alt="Routines: a feed watch named Release notes with its schedule, draft replies, and scan history" />
</p>

---

## Connectors

**Connectors** gives bots access to services, and lets you choose which tools need review.

- **Catalog and custom MCP.** Add a connector from the catalog or bring your own MCP server over Streamable HTTP, legacy HTTP+SSE, or stdio. Header values and tokens go into the local vault.
- **Per-bot grants.** A bot can call a tool only with an active grant, checked again when an approved draft runs. A stale editor cannot restore access you revoked.
- **Health you can see.** A connector counts as connected only after a successful tool check, and results expire after 15 minutes.
- **OAuth and discovery.** OAuth 2.1 with PKCE, metadata discovery, token refresh, and a local gateway so agents never see raw upstream tokens.
- **Import what you already use.** Settings scans MCP configs from Claude, Cursor, Antigravity, and Codex and moves literal secrets into the local keychain on import.
- **Taskmaster as an MCP server.** Outside agents can call Taskmaster's own tools with a scoped token:
  ```bash
  claude mcp add --transport http taskmaster http://127.0.0.1:8737/mcp --header "Authorization: Bearer <token>"
  ```

---

## Voice

Voice is opt-in. Talk to a bot from the web app, the desktop app, the floating **Orb**, or the phone.

- **Local speech.** A resident local speech worker listens with Cohere Transcribe 2 Nano and speaks with Kokoro. `faster-whisper` takes over when Nano is not installed or cannot run, then browser and cloud speech.
- **Talking while it works.** The microphone stays open during Talk. Speaking over a bot stops its voice. While its work runs, what you say is answered at once, passed to the work, or kept as the next turn. A small Ollama chat model decides and answers; without one, questions are answered from the job's live state and the rest goes to the work.
- **Wake word.** An optional local wake word works across Orb, the composers, bot chat, and mobile.
- **Phone and computer.** A phone sends what you say to your paired computer to be written down, and plays the bot's voice from it. Away from home the recording travels through your own Supabase project and is cleared there once it has been read. If the computer cannot listen, the phone uses its own speech recognition and only text is sent.

---

## Devices and phone

**Devices** pairs phones, manages the Chrome extension and Cloud Relay, and connects T3 Code or outside agents.

<table>
  <tr>
    <td width="74%"><img src="../.github/readme/devices-desktop.png" alt="Devices on desktop: pairing a phone, the Chrome extension, and Cloud Relay over Supabase" /></td>
    <td width="26%"><img src="../.github/readme/devices-phone.png" alt="Devices at phone width" /></td>
  </tr>
</table>

- **Pair a phone** with a one-time link or QR code from Devices. It works once and expires in 10 minutes. The phone connects directly over local Wi-Fi or Tailscale, or through the Supabase Cloud Relay when you are away.
- **T3 Code bridge.** Connect T3 over MCP from Devices with one-click sign-in and automatic verification. From the paired phone's Inbox, **Connect T3 Code** carries the sign-in request and one-time approval back to your computer; the verifier and MCP token stay on the PC.
- **Chrome extension bridge.** Bots can inspect and act in your signed-in Chrome tabs, with approval gates for sensitive actions such as checkout, send, delete, and publish, a blocked-domains list, and a **Pause bot control** switch. See [extension/README.md](../extension/README.md).
- **Dexter controls.** Optionally install, start, and stop the local Dexter desktop model from the web app or the phone, including through the relay.
- **Paired devices** can be revoked from the same page.

---

## Coding-run screenshots

| Locked Plan & Contract Approval | Inline Diff Review & Follow-Up Queue |
| :---: | :---: |
| <img src="../assets/screenshots/03-locked-plan-approval.png" alt="Locked plan approval card with Dictionary contracts" /> | <img src="../assets/screenshots/08-diff-gutter-comment.png" alt="Run diff with inline review gutter comments" /> |

| Interactive Live Preview | Provider Selection & Usage |
| :---: | :---: |
| <img src="../assets/screenshots/06-preview-tab.png" alt="Side-by-side worker activity and live code view" /> | <picture><source media="(prefers-color-scheme: dark)" srcset="../assets/screenshots/30-providers-dark.png" /><source media="(prefers-color-scheme: light)" srcset="../assets/screenshots/30-providers-light.png" /><img src="../assets/screenshots/30-providers-dark.png" alt="Provider configuration and model selection" /></picture> |

## Install

Download builds from the [latest GitHub Release](https://github.com/narensen/Taskmaster/releases/latest) (verify `SHA256SUMS.txt`). Desktop installers (`.dmg`, `.deb`, `.AppImage`, `.msi`, `-setup.exe`) are built by the `desktop` jobs of the release workflow; check the assets on the release you download, because v2.2.0 shipped only the Linux tarballs. Homebrew and winget manifests are in [deploy/packaging](../deploy/packaging/README.md) but are not published to a tap or to winget-pkgs from this repository.

| Platform | Asset / Command | Notes |
| --- | --- | --- |
| **Linux One-Liner** (`x86_64` / `aarch64`) | See the Quickstart in the [README](../README.md#quickstart) ([install-online.sh](../scripts/install-online.sh)) | Installs binaries into `~/.local/bin` and the web app into `~/.local/share/taskmaster/web`. |
| **macOS** (Apple Silicon & Intel) | `Taskmaster_<version>_aarch64.dmg` / `_x64.dmg` | Unsigned DMGs: right-click → **Open** on first launch. Ships signed updater bundles. |
| **Ubuntu / Debian** | `Taskmaster_<version>_amd64.deb` | `sudo apt install ./Taskmaster_<version>_amd64.deb` (`bubblewrap` and `python3-venv` recommended). |
| **Linux AppImage** | `Taskmaster_<version>_amd64.AppImage` | `chmod +x` and run directly on any distro. |
| **Windows** | `Taskmaster_<version>_x64-setup.exe` / `.msi` | Native desktop shell with WebView2. |
| **Cargo Binstall** | `cargo binstall tm-daemon` | Pulls prebuilt release tarballs (`x86_64` / `aarch64` Linux). |
| **From Source** | `./scripts/install.sh` | Builds `taskmaster`, `tm`, `tm-daemon`, `tm-review`, `tm-flow`, the web bundle, and an optional disabled user service (`systemd` / `launchd`). |
| **Chrome extension** | Load `extension/` unpacked | See [extension/README.md](../extension/README.md). |
| **Phone app** | `cd mobile && npm install && npx expo start` | Expo app for iOS and Android. See [mobile/README.md](../mobile/README.md). |

<details>
<summary><strong>CI Headless Code Review (GitHub Action)</strong></summary>

Drop [deploy/github-action/taskmaster-review.yml](../deploy/github-action/taskmaster-review.yml) into your workflows to run `tm-review` on pull requests automatically.

</details>

---

## CLI & Terminal UI

| Command | Purpose |
| --- | --- |
| `tm setup` / `tm doctor` | Detect provider CLIs, configure defaults, run preflight diagnostics |
| `tm run ["prompt"]` | Plan, lock contracts, approve, and build (`--mode`: `auto`, `code`, `agent`; `--eval`, `--pair`) |
| `tm ls` / `tm status [<id>]` | Inspect runs, pages, worktree branches, tokens, and USD cost |
| `tm watch [<id>]` | Stream live events and approve or reject waiting plans inline |
| `tm note [<id>] "<text>"` | Steer `master`, `workers`, `reviewer`, `verifier`, or `page:<id>` |
| `tm diff [<id>]` / `tm pr [<id>]` | Inspect the scoped run diff or open a GitHub pull request |
| `tm undo [<id>]` | Cleanly revert a merged run branch |
| `tm serve .` | Serve the web app on `127.0.0.1:8737` (`--lan`, `--tailscale`, `--offline`) |
| `tm-tui` | Rust TUI (`1–4` Views: Runs, Transcript, Diff, Git; `--once` supported). Build with `cargo build -p tm-tui`; not included in the Linux release tarball or `scripts/install.sh`. |
| `tm update [--check]` | Self-update installed binaries and web bundle from GitHub Releases |
| `tm config` / `tm issue` / `tm logo` | Manage settings, draft a secret-scrubbed issue for a Taskmaster failure, or print the emblem |

More subcommands (`approve`, `reject`, `resume`, `cancel`, `logs`, `preview`, `providers`, `report`) are available via `taskmaster --help`.

<p align="center">
  <img src=".github/readme/icon.png" width="84" height="84" alt="Taskmaster logo" />
</p>

<h1 align="center">TASKMASTER</h1>

<p align="center">
  <strong>One master plans the product. Up to 16 sandboxed workers build it in parallel. A different model checks every line.</strong>
</p>

<p align="center">
  <a href="https://github.com/narensen/Taskmaster/releases/latest"><strong>Download</strong></a> ·
  <a href="#standalone-cli">Standalone CLI</a> ·
  <a href="docs/GUIDE.md">Guide</a> ·
  <a href="docs/BENCHMARKS.md">Benchmarks</a> ·
  <a href="docs/RELEASING.md">Releasing</a> ·
  <a href="https://www.taskmaster-commons.duckdns.org">Website</a>
</p>

---

```console
$ taskmaster run
What should Taskmaster build? Add dark mode and a command palette, then wire tests.

taskmaster: starting run `run-e5ec5ba5` in /workspace/app
[plan]   master (claude) locked 3 contracts, 4 isolated worktrees
[plan]   ready — Approve and build this plan? [Y/n]: y
[worker] palette   -> worktree/palette   (codex)    [passed tsc + vitest]
[worker] theme     -> worktree/theme     (grok)     [passed tsc + vitest]
[review] reviewer  -> 0 findings · verifier confirmed · 100% checks passed
```

<p align="center">
  <img src=".github/readme/hero.webp" width="100%" alt="The Taskmaster Run Studio with the composer and a finished run" />
</p>

> **Taskmaster** is a local, multi-model coding harness, Run Studio, and desktop Computer Agent. Describe what you want once — from the terminal (`taskmaster` / `tm`), the desktop app, the Web UI, or a GitHub/GitLab issue — and it either plans, locks shared contracts, splits coding work across isolated git worktrees, and verifies the whole build, **or** operates your local computer inside a live black-bordered desktop sandbox.

It drives the coding CLIs already on your machine — **Claude Code**, **Codex**, **Grok Build**, **Antigravity**, and **OpenCode** — plus **OpenRouter** directly over HTTPS with its live `/api/v1/models` catalog. Assign any provider and model per role — **Master**, **Mid**, **Worker**, **Reviewer**, **Verifier** — pick suggested role lineups, or set `--worker auto` to route from your local scorecard.

---

## How a run flows

```mermaid
flowchart LR
  A["Prompt / Issue"] --> B["Master + .flow Atlas<br/>(Locks Contracts & Tests)"]
  B --> C{"Approve Plan"}
  C -->|Yes| D["Parallel Git Worktrees<br/>(Code Mode + Warm LSP)"]
  D --> E["Fast Checks & Merge Queue"]
  E --> F["Cross-Model Review<br/>& Red/Green Verify"]
  F --> G["Done: Diff / PR / Undo"]
```

---

## What makes it different

<table>
  <tr>
    <td width="50%" valign="top">
      <strong>Locked plans &amp; contract tests</strong><br/>
      Shared interfaces, Dictionary entries, and executable acceptance tests are committed before workers spawn, so parallel units cannot drift apart. Larger builds run in 2–6 phases tracked in <code>PROJECT.md</code>.
    </td>
    <td width="50%" valign="top">
      <strong>Parallel sandboxed worktrees</strong><br/>
      Up to 16 workers build simultaneously in isolated git worktrees behind a read-only OS sandbox (<code>bubblewrap</code> or Codex sandbox), merging back only owned files through a serialized merge queue.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <strong>Code Mode &amp; Warm LSP</strong><br/>
      Workers batch edits inside a sandboxed async JS runtime (<code>run_code</code>) with targeted <code>test(paths)</code>, while warm language servers (<code>tsserver</code>, <code>pyright</code>, <code>rust-analyzer</code>) stream diagnostics right after every write.
    </td>
    <td width="50%" valign="top">
      <strong>Cross-model review &amp; red/green proof</strong><br/>
      A separate Reviewer checks connections and OSV security advisories, a separate Verifier confirms findings against actual files, and a red/green proof gate validates fixes.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <strong>Daemon-mediated web &amp; local docs</strong><br/>
      <code>docs()</code> reads installed <code>node_modules</code>, Python <code>site-packages</code>, and Cargo sources offline first. Zero-config web search (DuckDuckGo + optional Brave/Tavily/SearXNG) and external fetches pass through an SSRF-hardened proxy with prompt-injection framing.
    </td>
    <td width="50%" valign="top">
      <strong>True RSI &amp; Errorography</strong><br/>
      Failures feed back locally into <code>errorography.json</code> and a stratified <code>(model, difficulty, language)</code> scorecard. On Taskmaster/harness errors, True RSI asks before drafting a secret-scrubbed GitHub issue.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <strong>Computer Sandbox &amp; Agent Team (<code>/computer</code>)</strong><br/>
      Opt-in local desktop automation with a native black-border sandbox frame, top HUD pill (<code>● Taskmaster Running | Stop</code> / <code>● Human Needed | Done</code>), a dedicated floating <strong>Taskmaster</strong> Agent Cursor, Wayland <code>RemoteDesktop</code> + X11 control, OCR-grounded <code>click_text</code> &amp; bounding-box centering, and automatic Human Intervention pause/resume for logins, 2FA, CAPTCHAs, and payments.
    </td>
    <td width="50%" valign="top">
      <strong>Rich MCP tools &amp; live previews</strong><br/>
      Built-in MCP extensions for accessibility browser automation (<code>browser_snapshot</code>, <code>browser_act</code>), PR/CI/Issues, warm LSP, managed dev processes, persistent memory, inline HTML UI previews (<code>render_ui_preview</code>), and user-configured MCP servers.
    </td>
  </tr>
</table>

---

## Computer mode (opt-in)

Open **Computer** in the left sidebar (`/computer`) to run autonomous desktop &amp; browser tasks outside of a coding repository:

- **Native sandbox frame &amp; dedicated cursor:** While a Computer Team session runs, Taskmaster frames your display with matte-black edge borders, a floating **`● Taskmaster Running`** capsule with a single **`Stop`** button, and a separate labeled **`Taskmaster`** pointer that glides and clicks independently of your own mouse.
- **Wayland &amp; X11 support:** Uses `xdg-desktop-portal` (`Screenshot` + `RemoteDesktop` with persisted restore token) on GNOME Wayland and `xdotool`/`scrot`/`wmctrl`/`xclip` on X11, plus local Tesseract OCR (`click_text`) and bounding-box geometric centering for accurate button clicks.
- **Human intervention:** Whenever an agent hits a login wall, GitHub sudo/2FA prompt, CAPTCHA, or credit card form, it pauses cleanly via `request_human_intervention` and switches the top pill to **`● Human Needed`** with a single **`Done`** button to hand control back.
- **Single-turn batching:** `computer_act` supports `wait_after`, `capture_after`, and `batch` steps alongside compact `1280×720` JPEG vision frames (keeping full-res cached locally for OCR) to cut LLM round-trips.

---

## Standalone CLI

No browser required. Install once and run `taskmaster` (or `tm`) from any project folder:

| Command | What it does |
| --- | --- |
| `tm setup` / `tm doctor` | Detect installed provider CLIs, pick defaults, and run preflight checks |
| `tm run ["prompt"]` | Plan, preview, approve interactively, and build (`--mode auto\|code\|agent`) |
| `tm ls` / `tm status [<id>]` | List runs (`--active`, `--limit <n>`) or inspect units, branch, tokens, and cost |
| `tm watch [<id>]` | Stream live phases, events, and agent activity with interactive approval |
| `tm approve` / `tm reject` | Approve a waiting plan or reject with a revised prompt |
| `tm note [<id>] "<text>"` | Steer or queue a note to `master`, `workers`, `reviewer`, `verifier`, or `page:<id>` |
| `tm diff [<id>] [--stat]` | Inspect the run branch diff (or a single unit via `--page <id>`) |
| `tm pr [<id>]` / `tm undo [<id>]` | Push and open a draft/ready GitHub PR, or cleanly revert a merged run |
| `tm config` / `tm issue` / `tm logo` | Manage roles, models, approvals, True RSI consent, or print the emblem |
| `tm update [--check]` | Check GitHub Releases and self-update the Taskmaster binaries &amp; web assets |
| `tm serve . [--lan \| --tailscale]` | Start the local Run Studio web server (`http://127.0.0.1:8737`) |

---

## Install

Verify any release download against its checksum (`sha256sum -c SHA256SUMS.txt`).

| Platform | How to install |
| --- | --- |
| **From source** | Run `./scripts/install.sh` — builds and installs `taskmaster`, `tm`, `tm-daemon`, `tm-review`, the Web Studio, and user service (`systemd` / `launchd`). |
| **Ubuntu / Debian** | `sudo apt install ./Taskmaster_<version>_amd64.deb` — installs Desktop app + `tm-daemon` (`bubblewrap` and `python3-venv` recommended). |
| **Any Linux** | `chmod +x Taskmaster_<version>_amd64.AppImage && ./Taskmaster_<version>_amd64.AppImage` |
| **Linux server (headless)** | Unpack `taskmaster-v<version>-x86_64-linux.tar.gz` and run `./install.sh` (`~/.local/bin` + `~/.local/share/taskmaster/web`). |
| **macOS** | Open `Taskmaster_<version>_aarch64.dmg` (Apple Silicon) or `_x64.dmg` (Intel); right-click → Open on first launch if unsigned. |
| **Windows** | Run `Taskmaster_<version>_x64-setup.exe` or `.msi`. |

Then run `taskmaster setup` (or `tm-daemon providers`) to detect and sign in to at least one coding CLI.

---

## Connect & MCP

Everything that reaches the daemon lives on **Connect** (`/connect` or `Ctrl+K` → *Pair a phone*):

- **One-click LAN / Tailscale pairing:** `tm serve . --lan` (or `--tailscale`) exposes one-time pairing links and QR codes whose secret rides after `#`, never touching server logs.
- **Remote machines:** Paste another machine's pairing link to monitor and steer its runs alongside local ones.
- **Outside agents over MCP:** Mint a scoped bearer token and connect Claude Code, Codex, or Cursor to `http://127.0.0.1:8737/mcp`:

```bash
claude mcp add --transport http taskmaster http://127.0.0.1:8737/mcp --header "Authorization: Bearer <token>"
```

---

## Benchmarks

| Benchmark | Setup | Result | Time | Notes |
| --- | --- | --- | --- | --- |
| **tinydb** (hidden tests) | Taskmaster | **24 / 24** | **~410s** | ~125k uncached input tokens |
| **tinydb** (hidden tests) | T3 Code / Native Antigravity | 24 / 24 | 1,279s / 1,432s | Baseline comparison |
| **calcx** (v2.0, offline) | Gemini (standard / Code Mode) | **24 / 24** | **199s / 277s** | TB-15: 245s standard, 198s Code Mode |
| **calcx** (v2.0, offline) | Grok Build (Code Mode) | **24 / 24** | **599s** | Down from 1,122s pre-2.0 (-38% input) |

Full methodology, logs, and caveats are in [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

---

## Pricing hook

Harnesses that do not report USD costs stay unpriced by default. To price forecasts and `ledger.jsonl` rows by `model_used`, configure `"prices"` or `"prices_file"` in `.taskmaster/config.json` / `~/.taskmaster/config.json`, `TASKMASTER_PRICES`, or `--prices <file>`:

```json
{
  "my-model-id": { "input": 2.0, "output": 8.0, "cached_input": 0.5 }
}
```

---

## Develop

```bash
cargo clippy --no-deps -p tm-core -p tm-harness -p tm-daemon --offline --all-targets -- -D warnings
cargo test -p tm-core -p tm-daemon --offline --lib
npm run typecheck --prefix web && npm run build --prefix web
cd web && npm run e2e
```

See [docs/GUIDE.md](docs/GUIDE.md), [docs/ROADMAP.md](docs/ROADMAP.md), and [docs/RELEASING.md](docs/RELEASING.md) for architecture details and release signing. Licensed under **MIT**.

---

```text
                                      :+*#%@+
                                == .#@@@@@%:    :-:
                             -@@* +@@@@@%=.-+*@#+#%##-
                           :%@@%:*@@@#-. :+=:+@%:.*@@*##+-
                          :@@@@=-@#.   -#=+##   . :..=-.#-@=
                       =:.@@@@- :-+##*:    ..           -.-%:
                     .%@--%:=-#@@@@%=       :*@@@@@#+-   :-=-
                    .%@@+- .#@@@@%-   .  =@@@@@@@@@@@@@@=   .#@:
                    #@@@+ +@%*-   +#%#: =@@@%+-:   -*##@@@:   +*
                    @@@@:-::-=  . .     =@@-----:.    :@#+@+ .:--
                 +: %#+-:%@@@:*@@@@#.  -@%.  :*@@*   .#@@+ .-  +
                :@@.=- #@@@*.=.       -@@@@@@@@@@*::%@@@@@@: . .*.
                =@@@ .*=:     .*+=-   %@@@@@@@@@@@@@@%@*-..--. .#=
                :@%@: *@@@%-        =  .-@@@@@@@@@@+=:..    -   -.
                 =%.:%==.          *+@#@@@%@@@@@@@@@%%#+-..:@= .=
                  :.== %=          :+%%@@@@@@@@@@@+. .-==:  +@- .
                .%- ==             =-.-+=-##=:%@+= -@@@=  :+ +-
                 +@@:#=:   =::.=++.%%#%+@%*%%@%-=*@@@@@@@@*=-::
                  -==%%.   :*++@@* -*:.*=:+%#:#@%=%%*@@@%%*@#:*
                   -%=-       ..   *#+ :#=#.  ... =-*:=.   -*%@-
                   :%-  +:          =  +=     :.            .*.#.
                    .-:#*       +@#                            -:
                      #=+-     =@@@#.                         .=
                      +%       #@@@@@.                       :
                       .=:::   %@@@@@@..++=-:           ..
                          @:   @@@@@@@#+@@@@@@-       =-%#
                          .#-  @@@@@@@@@@@@@@=         .@@.
                               @@@@@@@@@@@@*.          =@@*
                              .@@@@@=+@@@@@*     +=    *@*--*%@@@@@%+
                              :@@@@@= +@@@%.   *@*      -%@@@@@@@%@@@@%-
                              -@@@@@-  *@@-  .#@%.  :+%@@@%*-          :.
                    -#%#-. =%*+@%*@@-   *+   +#-.=#@@@@%-.:=*#%@@@@@@@@%*-
                  *@@#.  +@%. @@#.@@-       .+%@@@@@@%@@@@@@@@@@@@@@@@@@@@@%.
             :*@@@@@%:  +#- :%@@= -+.  :=#@@@@@@@@@@@%*+*%@@@#=.         .-*@#.
           .%#=:.   :***#%-.#*-.  :+#@@@@@@@@@@@*-:..+%@@@#:    :*%@@@@@@%*: .-.
          =+++-.  +#-#@@%=@- -#@@@@@@@@@@@#-     .*@@@@@-     +@@@@@@@@@@@@@@*
      .*@@@@@@@@-*=%@@@@%+@.-%@%%##+=:       .-#@@@@@+.    .*@@@@@@@@@@%%%@@@@@-
    :%@%+-..    =#+@@@@+*#.              -*%@@@@@@*.     :#@@@@@@@*-.       :*@@+
   +#.    -+%@%-.@%=-+%%:  -@@@@%%@@@@@@@@@@@@@%-      :@@@@@@@+               -@-
     :*@@@@#-  :+:.::   ..   :+#@@@@@@@@@@@%*:      :*@@@@@#=                    -
   +@@@@*:   +%@-   : : :#-       .:::::.        -*@@@@@*-
 .@@@@-    *@@#.   ** :@.+@%.                -#@@@@@%=
.@@*.    =@@@#    -@%. %%-%@@*.     .=*%%@@@@@@%*-.
++.    :%@@@*     #@@- .@@*%@@@#:       .....
      -@@@@+     :@@@*  =@@@@@@@@@*
     .#@@@*      -@@@@:  =@@@@@@@@@@@+.
        -#.      =@@@@%    =%@@@@@@@@@@@%+:
                 :%@@@@@      .+@@@@@@@@@@@@@@+:
                    :+#%#.           .:--======--:.
```

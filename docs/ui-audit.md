# UI audit: flaws, inventory and coherence

Baseline captured on Dec 12 2026. Based on `origin/main` at 163a1c1. This document describes what exists and what is wrong. It does not prescribe a design.

Scope: the web app (`web/src`, also the Tauri desktop shell), the mobile app (`mobile/`), and the public site (`site/`).

How this was made: source was read first, then the build was run. The app was served by a locally built daemon plus the scripted fixture daemon (`crates/tm-daemon/examples/ui_fixture.rs`, no model, no provider keys), with three seeded finished runs and a few seeded bots, under a throwaway home directory bound to localhost. Every route was captured with headless Chrome at 1440x900 and 390x844 in dark mode, some pages in light mode, plus open states, empty states on a fresh daemon, simulated API failures and sign-in. 116 screenshots are in `docs/ui-shots/`. Fonts, colors, widths and overflow come from computed styles in the running page. Source references are `file:line` on that commit.

Not captured, or only read in source: Race (needs two installed providers), Shared run (needs a share link), real subagent pages (the fixture runs have none), the Tauri desktop window, the mobile (React Native) app itself, the public site, and anything needing real provider output (live running states, approvals, limits).

Shot names: `d-` desktop 1440x900, `m-` mobile web 390x844, then `dark` or `light`, then the page. Example: `d-dark-home.png`. Duplicate bot names in the bot shots come from the seeding, not the app.

---

## Delivery record

A check mark in the index closes that specific issue. The descriptions and references below preserve the baseline. New captures are in numbered subdirectories under [ui-shots](ui-shots/). The original shot set was absent from this checkout.

### 01 · Setup and build

- F1 fixed in 2cca0d3. The client accepts stdio, HTTP and legacy SSE. Discovery and invocation now agree on SSE, including a project with only that connector. The OAuth action starts sign-in.
- F11 and §1.3 fixed in cde72ef. Removed four personal placeholders. Pairing and password sign-in each have a primary action. The unreachable state offers a host change or retry, with instructions for locating a pairing code on a reachable host.
- Additional defect found during the walkthrough. Opening Connection on a project without actions or tracked folders crashed the app. The daemon now returns arrays, and the client also handles omitted fields from earlier versions.
- Web build, type check, lint, workspace Clippy, the Rust legacy SSE dispatch test and ten browser tests covering setup, connection and sharing passed. The new lint command runs in CI (a9ac671).
- [Desktop sign-in](ui-shots/01-setup/d-signin.png) · [Phone sign-in](ui-shots/01-setup/m-signin.png) · [All setup captures](ui-shots/01-setup/). Shell overflow remains visible in these baseline captures of signed-in pages.

### 02 · Navigation and starting work

- F5, F6 and F10 fixed in 77b09e6. Replaced history tabs, nested navigation groups and the Studio switch with one list, search and explicit split view. Kept the bot list in context. Removed the duplicate Usage control. Phone tools now open from the title bar. The drawer restores focus on Escape. Missing links offer a route home. Project tools (`67fd5de`) now separates dev server & scripts, collapsible Network reach, and Release disclosures with plain-text status.
- F7 and ``1.4–1.5 fixed in 00f39c9. Both addresses use one centred composer. Drafts and attachments survive switching project modes. The options dialog scrolls between a fixed title and Done action, including at 320 × 520. Templates and advanced controls open on request. Replaced the board, strip, extra list dialog and separate Needs you rail with one recent list prioritising decisions. Search and the virtualized sidebar retain the full history.
- Additional fixes in 24c19ba, 1df97e0, 33e84db and 1001997. Starting early waits for the selected provider. Model setup can recover from a failed check. Invalid requests do not create or switch projects. First-turn files are staged before launch, including across race entrants.
- [Home](ui-shots/02-start/d-home.png) · [Phone Home](ui-shots/02-start/m-home.png) · [Options](ui-shots/02-start/d-home-Options.png) · [Phone options](ui-shots/02-start/m-home-Options.png) · [More captures](ui-shots/02-start/). At 320px the title bar, sidebar, form, options and directory passed computed tests for neutral colors and content width. F20 remains open for other views.

### 03 · Runs, in progress

- F8 fixed in 22c6163 and 9dea595. Machine files no longer count as project changes in Git review, CLI totals, patches or reports. Review tests now build distinct source pages in the shared fixture repository. An empty source diff no longer passes for a useful review.
- F9 fixed in f02d58b. Agents opens on the people and models recorded in the run. Selecting a participant jumps to their activity. Worker controls and errors stay separate, so a failed worker request cannot hide the run. Removed the duplicate footer action. [Agents](ui-shots/03-runs/d-run-Agents.png) · [Phone agents](ui-shots/03-runs/m-run-Agents.png)
- §1.6 now has Plan, Activity, Agents, Review and Usage. Existing deep links and shortcuts 1–5 still work. File tools wait for a selection unless the user has chosen preview first. The phone sheet traps focus. Removed the redundant phase strip because a merge could make it claim verification had passed. A narrow Plan shows an ordered dependency list. Usage fits two or four columns. [Activity](ui-shots/03-runs/d-run.png) · [Phone plan](ui-shots/03-runs/m-run-Plan.png) · [Usage](ui-shots/03-runs/d-run-Usage.png)
- Activity owns checkpoints, including retry, a note and budget for forks, and confirmation before restoring. Removed the duplicate list and request. Review opens on changed files and groups secondary actions in Review tools. The run header keeps the single confirmed Undo. Failed file loads offer retry and closing or switching a file with edits asks first. [Review](ui-shots/03-runs/d-run-Review.png) · [Phone tools](ui-shots/03-runs/m-review-tools.png) · [Phone checkpoints](ui-shots/03-runs/m-checkpoints.png)
- The daemon, web and phone separate recorded check results from requests, timeouts, warnings and merges. Finished summaries omit the serialized plan while preserving the transcript. [Result](ui-shots/03-runs/d-summary.png) · [Phone result](ui-shots/03-runs/m-summary.png)
- P3 recovery in 56b3b12. A temporary Git repository reproduced loss of a locked worktree’s draft. Retries now use another label and preserve both locked and unlocked occupied worker directories. Cleanup respects Git refusing removal.
- §1.6 overlap resolved in 18aa8ad. Review owns all current changes, including links from a unit or the run totals. Removed the duplicate scope controls. Attempts keeps the saved patches from earlier worker tries, with per-unit selection, search, split view and notes. Old panel preferences open Attempts. [Desktop](ui-shots/03-runs/d-attempts.png) · [Phone](ui-shots/03-runs/m-attempts.png)
- **Verified in §1.6–10** · A scripted conversation with 200 follow-ups opens with the latest 20 previous turns. Earlier batches and individual search results stay reachable. Failed or stalled paging stops with a retry at the same cursor. A failed first read can also recover. At 320px the turn label and request occupy separate rows. [Desktop](ui-shots/03-runs/d-history.png) · [Phone](ui-shots/03-runs/m-history.png) · [Retry on desktop](ui-shots/03-runs/d-history-retry.png) · [Retry on phone](ui-shots/03-runs/m-history-retry.png)
- Still open in §1.6–10 are sustained live sessions and remaining visual states. The 320px checks cover navigation, overflow and neutral colors on the tested paths. F20 remains open elsewhere.
- F18 fixed for fixture coverage. Created a two-provider race and an interactive share on the scripted daemon and opened each at both sizes. [Race](ui-shots/03-runs/d-race.png) · [Phone race](ui-shots/03-runs/m-race.png) · [Shared run](ui-shots/03-runs/d-shared.png) · [Phone share](ui-shots/03-runs/m-shared.png). Updated in 4bfea17 and 6175e6d. Race stacks providers when space is tight, pauses on stale comparisons, confirms a merge and bounds preview startup. Shared runs handle missing and expired links, expand long histories and preserve failed guest drafts. Read-only shares omit the form.
- §1.7 fixed in 9653fda. Subagent details open from the parent, offer sibling navigation, show plain status and recover failed reads. A 201-event bot stream needed two successful session reads. [Run subagent](ui-shots/03-runs/d-subagent.png) · [Phone](ui-shots/03-runs/m-subagent.png) · [Bot subagent](ui-shots/03-runs/d-botagent.png) · [Phone](ui-shots/03-runs/m-botagent.png)
- §1.9 in ccc955b. Reviews owns independent findings and Issues. A related review links back to the run for changes. The form survives tab changes. Tracker and review failures have separate retries, with no misleading empty list. A stopped review reads Cancelled. Risk is plain text in the run. [Reviews](ui-shots/03-runs/d-reviews.png) · [Phone form](ui-shots/03-runs/m-newreview.png) · [Issues](ui-shots/03-runs/d-issues.png) · [Phone report](ui-shots/03-runs/m-review.png)
- Subagent, issue and standalone review images use scripted responses. Guest feedback and winner selection also passed with the fixture daemon. Live tracker accounts and real provider activity are unverified.

### 04 · Bots, in progress

- F3 and F17 fixed in 399fc15, d8c3040 and c9e0fb0. An interrupted directory request offers Retry without triggering a global reconnect cycle. Failed edits keep unsaved changes. Duplicate names are rejected at the form and store. Older collisions receive distinct names and retain their IDs.
- §1.12 now has a single roster with activity, a description field and secondary manual setup. Removed tinted avatar tiles, swatches and the built-in bot hero. Existing grants survive unrelated edits. Inbox now brings open requests together across bots.
- F12 fixed in 6a8f071, cba717a, 78c8f65 and 57423e5. Inbox lists run decisions, questions, routine offers, drafts and recent watch scans, including quiet scans. The direct connection pages through 80 open requests at a time. Relay snapshots prioritize pending requests and indicate when older requests need a direct connection. The daemon retains open and sending requests when trimming completed activity.
- Draft review shows the stored message and destination. Send compares the reviewed connector payload under the same lock used to claim delivery. Older clients must update before sending. The 320px browser checks cover an interrupted load, quiet scans, a failed edit and a successful retry. Delivery was intercepted in the test. Live delivery, native device interaction and voice readback still need verification.
- [Inbox](ui-shots/04-bots/d-inbox.png) · [Phone Inbox](ui-shots/04-bots/m-inbox.png) · [Review draft](ui-shots/04-bots/d-draft.png) · [Phone review](ui-shots/04-bots/m-draft.png)
- F14 fixed in 6d8a53e. Older Computer shortcuts replace their history entry with Bots. Session links resolve the owning bot, even if the requested turn predates the latest 20. The test opens the second of 25 requests and preserves a prefilled prompt.
- F15 fixed in 467234a. One Tools button opens a selector with all eight destinations. Escape returns focus. At 320px the covered chat is inert and the panel fits. Choosing a suggested task preserves an existing draft. Removed chat artwork, the linked count and unused suggestion styles. The separate Routines and Computer settings editors still need consolidation.
- [Chat](ui-shots/04-bots/d-chat.png) · [Phone chat](ui-shots/04-bots/m-chat.png) · [Tools](ui-shots/04-bots/d-bot-tools.png) · [Phone tools](ui-shots/04-bots/m-bot-tools.png)
- [Directory](ui-shots/04-bots/d-bots.png) · [Phone directory](ui-shots/04-bots/m-bots.png) · [Failed request](ui-shots/04-bots/d-boterror.png) · [Phone retry](ui-shots/04-bots/m-boterror.png) · [Editor and light theme](ui-shots/04-bots/).

### 05 · Settings, in progress

- §1.17 and §1.19 in ad2d82b and 6f8a982. The settings form waits for saved data and offers retry. Speech engine status loads independently. Missing provider metadata no longer silently clears a saved model. The phone menu scrolls away from the form, selects use the available width and the Virtual Chrome action wraps. The regression checks the actual hit targets after scrolling at 320, 390 and 768px. [Computer settings](ui-shots/05-settings/d-computer-settings.png) · [Phone](ui-shots/05-settings/m-computer-settings.png)
- F4 fixed in 5b13679. Models checks provider status, model catalogs and profiles independently. Failed checks settle with guidance. Provider and runtime information can recover in place without losing the rest of the list. The layout uses rows and bare status text. The 320px regression covers setup failure, catalog diagnostics and recovery. [Desktop](ui-shots/05-settings/d-models.png) · [Phone](ui-shots/05-settings/m-models.png)
- F16 fixed in a4c09e1. Agents starts with project providers. Permissions owns approvals, sandbox, web access and reporting. Computer owns desktop access. Help owns updates. Saved section links still resolve, including links with an obsolete category. Rejected approval saves restore the saved option.
- §1.17 navigation fixed in a4c09e1. Removed the duplicate jump list because search now opens and focuses each section. Desktop uses one keyboard-operated category list. Phones use one selector with the first control in view at 320px. Preference categories moved up. Shared section widths and larger hints are in place. Tools, device and schedule consolidation remain open.
- [Agents](ui-shots/05-settings/d-agents.png) · [Phone](ui-shots/05-settings/m-agents.png) · [Permissions](ui-shots/05-settings/d-permissions.png) · [Phone](ui-shots/05-settings/m-permissions.png) · [Computer](ui-shots/05-settings/d-computer.png) · [Phone](ui-shots/05-settings/m-computer.png)
- §1.16 and §4.13 of the bots plan, partial in 722fbd0. Settings search opens Custom MCP directly. The form labels each field, separates OAuth overrides, rejects incomplete secrets and malformed headers, and preserves input on failure. All manually entered header values go through the vault. A test checks the server list and project file for a generated marker. Switching transports unmounts the old transport’s credentials. [Desktop](ui-shots/05-settings/d-custom.png) · [Phone](ui-shots/05-settings/m-custom.png)
- §1.16 navigation and layout fixed in a491ab1 and 679a840. Models, Connectors and Devices have separate destinations. Old MCP settings links redirect to Connectors. Outside agents use Devices because they access this host. Removed duplicate links to chat and webhooks and the unusable GitHub Actions snippet. It invoked an uninstalled CLI without a PR number. The review CLI remains available.
- §4.13 partial. A saved connector starts as not checked. A local HTTP fixture verified unreachability, a sign-in challenge, a successful tool check, grants, read-only marking, schema pinning and reset. Older name-only permissions require review again. Stale edits cannot restore revoked grants. Mobile shows the observed state of granted connectors. Live OAuth, multiple service accounts, provider-specific presets and full phone management remain unverified.
- [Catalog](ui-shots/05-settings/d-catalog.png) · [Phone](ui-shots/05-settings/m-catalog.png) · [Setup](ui-shots/05-settings/d-connector-setup.png) · [Phone](ui-shots/05-settings/m-connector-setup.png) · [Grants](ui-shots/05-settings/d-grants.png) · [Phone](ui-shots/05-settings/m-grants.png) · [Devices](ui-shots/05-settings/d-devices.png) · [Phone](ui-shots/05-settings/m-devices.png)

### 06 · Routines and watches, verified locally

- In 54052b9, first-seen articles without social metrics can now reach the default alert threshold. The previous maximum for an unweighted feed was 0.6625 against a threshold of 0.78. Undated entries get a one-hour age estimate. Empty scans no longer switch the desktop.
- A watch edit retains the last claimed minute. The scheduler checks the saved routine again after polling, before committing source progress. A changed or deleted routine discards the outdated result.
- F13 fixed for naming and feed setup in dab2120, d42ed14 and c16a3b5. Choose New routine → Trigger → Feed watch for RSS, Atom and JSON feeds. File change monitors a path. The watch editor preserves the selected bot, schedule, filters, output, and paused state after reload. Old clients cannot silently convert a feed to a recurring task.
- 275e53d applies the shared network resolver and a 2 MiB limit to feed responses. Preview ranks a copy of the sources without writing cursors, history or seen items. A local Rust fixture verifies repeated preview. Chromium uses a scripted positive response and the real daemon for a blocked address, create, pause, edit, reload and deletion.
- 42a3cfc separates failed workflow and macro reads from empty states. A section link survives reload and browser Back. Computer settings links redirect to the existing Settings category.
- `e696e8c` and `32a9c11` complete §4.12 engine and UI coverage: added read-only MCP connector source adapter (verifying bot grant, connector health, and read-only tool classification with automatic URL/RSS fallback when unavailable or signed out), ordinary HTML page monitoring (`kind: "url"`), RFC 2822 timestamps, independent `digest_times` scheduling outside scan cron with `quiet_hours` deferral and rollback on failed delivery, cross-kind routine execution history (`GET /api/computer/routines/history`), and expandable advanced filters/caps/digest UI. `af0ea2c` adds native mobile routine toggle, run-now, and feed-watch creation with private URL/token stripping across direct and relay paths.
- [List](ui-shots/06-routines/d-list.png) · [Phone](ui-shots/06-routines/m-list.png) · [Watch](ui-shots/06-routines/d-watch.png) · [Phone](ui-shots/06-routines/m-watch.png) · [Workflows](ui-shots/06-routines/d-workflows.png) · [Phone](ui-shots/06-routines/m-workflows.png) · [Macros](ui-shots/06-routines/d-macros.png) · [Phone](ui-shots/06-routines/m-macros.png)
- Remaining external limits: sustained multi-hour live watch soak and real third-party OAuth/outbound delivery cannot be verified without live accounts.

### 07 · Native, mobile parity & connectors cleanup

- In `bea0950` and `e696e8c`, new relay snapshots exclude private feed URLs, `watch_path`, `webhook_token`, and raw backoff errors. The mobile client also strips those fields from older host snapshots (`af0ea2c`).
- In `ee09ec9`, relayed `tm_interactions` approval payloads carry `project` and `project_name`, and the unusable `finance-reader` (`https://mcp.finance.local/readonly`) catalog preset was removed with a regression guard against `.local`/`.internal`/`localhost`/`example.*` presets.
- In `d72c488`, mobile relay `listRuns()` and `listApprovals()` scope to `activeProject`, archived and active snoozed runs stay out of Inbox (with an `Archived (N)` toggle in Runs), run progress activity deduplicates via `runProgressKey`, approval notifications key by `hostKey` and guard against host switches, and preview startup polling is bounded (`MAX_START_POLLS = 15`).
- F19 code parity is complete (shared monochrome palette, unified menu, Home/Inbox, routine/watch controls, wake-word preference, scoped relay lists/approvals, 22 mobile logic tests + `tsc --noEmit` passing, Tauri all-targets check passing). Physical Android/iOS device runs and live cloud relay migrations remain unverified.

### 08 · Knowledge, Files, Profiles, Voice & Visual Guard

- `c7de04d` unifies Knowledge (`/knowledge`, `/dictionary`, `/errorography`, `/skills`) under one monochrome `"Knowledge"` hub with `"Mistakes"` naming, desktop underline tabs + mobile `<select>`, `<Loading>`/`<Problem onRetry>`/`<Empty>` states, and neutral `--ink` churn bars (removing all `.studio-pill`, `.count-pill`, `.tone-indigo`/`.tone-violet`, and gradient hue leaks).
- `27b7709` makes `FilesPanel` single-pane on phones with a `← Files` back button and retryable list errors, and scales Provider profiles (`Providers.tsx`) with search (>4 profiles), clean two-line rows, neutral `"key saved"`, and a collapsible `Add profile` form.
- `7f41097` fixes **F2**: rebuilds `/orb` on pure monochrome black with bare glyph controls, plain-text status, visible mic and hands-free controls, and wires `voice_wake_word` across Orb, Home/Run `DictateButton`, `AssistantWorkspace`, and mobile `BotsScreen`; tidies bot chat pickers and moves Desktop tools install hints into a collapsible details block.
- `544d997`, `67fd5de`, `4a44400`, and `96f9d2a` fix **F20**: remove all remaining boxed status pills (`.studio-pill`, `.needs-pill`, `.comp-handoff-pill`, `.server-state-pill`, `.server-pill`), neutralize the dirty git icon and pre-hydrate boot splash (`#000000`, `#f5f5f5`, `#8a8a8a`), and enforce `web/e2e/taste-guard.spec.ts` across all 14 primary routes at 1440px, 390px, and 320px for zero horizontal overflow, zero boxed pills, zero decorative icon tiles, and zero dark-mode hue accents.
- `43c938a`, `1f58660`, `bad7638`, and `4bb15a0` close remaining coherence and site polish gaps: Command Palette now surfaces Bots ahead of project files (filtering out `.taskmaster/` and `.flow/` internals), groups commands into `This run`, `Go to`, `Actions`, and `Modes` without redundant `"Commands"` hints, and covers all destinations (`Inbox`, `Routines`, `Files`, `Knowledge`, `Connectors`, `Devices`, `Orb`); RunView plan counts and file globs render as clean borderless inline text; Settings renames `Theme Studio` to `Theme & colors` and links project schedules to Routines; the public site keeps dark mode monochrome, adds an inline quick-install command in the hero, and describes Bots, watches, connectors, and phone pairing.
- [Knowledge](ui-shots/07-knowledge/d-knowledge.png) · [Phone](ui-shots/07-knowledge/m-knowledge.png) · [Files](ui-shots/07-knowledge/d-files.png) · [Phone](ui-shots/07-knowledge/m-files.png) · [Profiles](ui-shots/07-knowledge/d-profiles.png) · [Phone](ui-shots/07-knowledge/m-profiles.png) · [Orb](ui-shots/08-voice/d-orb.png) · [Phone](ui-shots/08-voice/m-orb.png) · [Public site](ui-shots/09-site/d-site.png) · [Phone site](ui-shots/09-site/m-site.png)

See the [milestone report](overhaul-progress.md) for local commits, file statistics, captures and verification limits.

## 1. Flaws

Evidence is a shot name, a source location, or both. The tag at the start of an item says whether it is visual (V), functional (F) or naming/coherence (C). F1 to F20 keep the numbering from the earlier plan.

### 1.1 Global: stylesheets, tokens, fonts, components

- **V. `styles.css` bloat.** One file, 27,342 lines, 450 comment blocks, appended in layers. `--bg` is redefined at lines 10, 16393, 19084, 20898 and 24474 (dark, light, slate surface and more). 681 `!important`. 4,558 `var(--` uses against 328 raw 6-digit hex values. `web/src/styles.css`.
- **V. Inconsistent font declarations.** The first token block (`styles.css:1-113`) says "Ubuntu Mono is the only face" and makes `:root`, `.theme-light` and `.theme-dark` identical. `docs/DESIGN_SYSTEM.md` describes Inter and a 30px display size. The running app renders **Geist Variable, 13px body, 22px h1, 12.5px inputs**, with Ubuntu Mono only for code, paths and `.mono` (12px), set by a later layer (`styles.css:18013`). Computed style on `d-dark-home`. The doc and the first block are dead weight, and which rule wins on an element cannot be read off the source.
- **V. Light theme layering.** The theme toggle (`shell/TitleBar.tsx:141`) switches `theme-light`. It works today as a proper inversion with gray card fills on a white canvas (`d-light-home`, `d-light-knowledge`, `d-light-palette`), but it is produced by later patch layers (`styles.css:8321, 16456, 17507`) overriding the first block.
- **V. Hue leaks.** Computed-style audit of 7 pages:
  - green `#34D399` on 44 elements of a finished run: done glyphs, `+280` counters, the "Verified & scoped" chip, Mission DAG edges (`d-dark-run-bookshop`, `d-dark-run-lens-mission`, `d-dark-run-lens-review`);
  - amber `#FBBF24` text on every page but Home: the git "dirty" chip in the title bar (`* master · dirty`) and "Blast · 4 files";
  - blue 3D bot avatars in the sidebar and Bots page (`d-dark-bots`);
  - a 12-color picker including pink, red, orange, yellow in the bot editor (`d-dark-bot-editor`);
  - orange-to-pink gradient bars under "Git churn hotspots" in Knowledge (`d-dark-knowledge`);
  - `studio-pill tone-indigo/violet/cyan/emerald` from `--v-*` hue tokens (`styles.css:5351-5357`), `kpi-card.tone-*` colored top borders (`styles.css:6006-6009`), per-bot `--bot-glow` (`pages/Bots.tsx:131-200`);
  - red-tinted error banners (red is only for errors);
  - the mobile app uses its own green, amber and red on a different base (`#09090B` versus web `#000`; `mobile/src/theme.ts`).
- **V. Boxed status (pills).** A rounded-rectangle test on bordered or filled text elements found 1 to 3 per page. Seen: run header "Done" and "+280" boxed; phase stepper "1. Plan, 2. Build, 3. Review, 4. Verify" as four pills; review lens green "Verified & scoped" and amber "Blast · 4 files"; Home mode strip (New project, Clone, New run in X) and Strip/Board capsule; sidebar Studio/Focused capsule; Settings left rail rounded selected state (`d-dark-run-bookshop`, `d-dark-home`, `d-dark-run-lens-review`, `d-dark-settings`). In code about 30 sites: `needs-pill` (`App.tsx:478`, `Gallery.tsx:994`), `studio-pill` (ReviewLens, MissionLens, TelemetryLens, SwarmLens, InteractionCard, McpAppFrame, OpsPanels), `review-risk-pill`, `plan-pill`, `plan-dep-pill`, `agent-subagent-pill`, `comp-handoff-pill`, `usage-card-pill`, `pill small` (`UserMemoryPanel.tsx:153`), `lens-badge`, mobile `switchPill` (`mobile/App.tsx` styles).
- **V. Icon tiles.** The Orb shows its logo in a rounded tile (`d-dark-orb`).
- **V/C. Several tab implementations.** At least six: `ui.tsx` Tabs, `.seg`, `.studio-tab` (Knowledge), `.comp-drawer-tab` (Routines, assistant drawer), `.settings-bar-tab` (Settings), `.lens-tab` (Run). `ui.tsx` itself is small (Badge, Dot, Spinner, Empty, Loading, Problem, Stat, Tabs, Field, Code, Switch) and pages build their own on top.
- **V. Inconsistent page headers.** `page-head` with `page-lede` (Providers, Connect, Skills, Dictionary), `bots-header`, `knowledge-head`, `page-title row gap small` with a title icon (Routines), `home-above` (Home), none on Files and Run.
- **F. Uneven empty, loading and error handling.** Present on most data pages through `Loading`, `Empty`, `Problem`, but Bots uses plain `small muted` text (`Bots.tsx`), Race uses a bare `<p>` (`Race.tsx:97`), the 404 is a bare heading (`App.tsx:344`), and mobile screens each do their own. Empty states for Reviews, Skills and Home are reasonable (`d-dark-reviews`, `d-dark-skills`, `d-dark-empty-home`).
- **F. No automatic check for the taste rules (F20).** Pills, hue accents and colored bot art all shipped.
- **F. Test coupling.** E2E specs (`web/e2e/*.spec.ts`) depend heavily on `data-testid` values and some class names.

### 1.2 Shell: sidebar, title bar, workspace tabs, palette, split, popups

- **V. Sidebar nav clips.** Four stacked zones (bots list, nav groups, Studio/Focused capsule, runs list) share 900px, so the nav region is only about 200px tall and scrolls inside itself. Expanding Knowledge or System clips rows ("Dictionary", "Providers" cut in half; `d-dark-knowledge`, `d-dark-providers-loaded`). (F10)
- **V/C. Busy sidebar.** 4 collapsible groups and 12 destinations (Studio: Home, Bots, Routines; Work: Reviews, Files; Knowledge: Knowledge, Dictionary, Errorography, Skills; System: Providers, Connect, Settings), plus a Studio/Focused mode toggle, a bots list, a run list and footer buttons (`App.tsx:84-110`, `1625-1700`). Focused mode hides the Knowledge group only (`d-dark-home-focused`).
- **V. Title bar crowded.** Right side holds a token counter (`35k`), an "Approvals off" dropdown, "Launch server", "Notifications", "Usage" and three bare glyphs (split, terminal, theme) (`d-dark-run-bookshop`).
- **F/C. Usage twice.** "Usage" in the title bar and "Provider usage" in the sidebar footer use the same component (`UsageControl.tsx`) (probe of the running page).
- **F/C. "Launch server" mixes three things.** Its popover mixes a dev web server launcher, a network reach selector (Local only, LAN, Tailscale) and a "Ship & release" block with "1 uncommitted" (`d-dark-titlebar-launch`). The label also sounds like the daemon.
- **V. Title bar overflows on phones (F6).** Horizontal scroll on every page except sign-in; document width 396 to 619px on a 390px viewport. The title bar's right action group (`.tb-actions`) measures 559 to 619px; on Home the gallery strip cards reach 554px. The breadcrumb collapses to one letter ("S", "B") next to a git chip (`m-dark-bots`, `m-dark-settings`, `m-dark-home`). Measured in the running page.
- **F. Workspace tab pileup (F5).** A tab is added for every page visited and never closes by itself: 9 tabs after a short tour, labels truncated (`d-dark-tab-pileup`). It looks like browser tabs but behaves like history. The tab bar also appears on phones (`m-dark-bots`, `m-dark-run-bookshop`).
- **V/F. Palette lacks context.** It opens instantly. Three groups (Projects, Runs, Commands); every command row shows the word "Commands" as its hint; no preview, no recents, no scoping beyond the footer text (`d-dark-palette`, `d-dark-palette-commands`).
- **F. Global popups cover content.** Computer handoffs and run interactions open as fixed bottom-right popups (`ComputerInterventionPopup`, `RunInteractionPopup`, `App.tsx:1843` onward); they are separate from the bot card stack.
- **V. Mobile web bottom bar.** Items are Home, Runs (opens the drawer), Bots or Files, Palette (`App.tsx:1780-1840`). The drawer and bottom bar work, but the Runs item duplicates the drawer's runs list.

### 1.3 Sign-in (`pages/SignIn.tsx`, 303 lines)

- **V.** Centered card on a slightly lighter gray (`#131316`) than the app's black, two tabs (Pairing code, Create login); the source lists three `role="tab"` entries (`SignIn.tsx:121-145`), a daemon line "this server · v2.2.0 · change" (`d-dark-signin`, `m-dark-signin`).
- **F.** Methods are shown with equal weight. The unreachable state is a red banner with the form still below it. The page does not say where the pairing code is printed (daemon log).

### 1.4 Home (`pages/Gallery.tsx`, 1112 lines)

Shots: `d-dark-home`, `d-dark-home-options`, `d-dark-home-model-picker`, `d-dark-home-board`, `d-dark-home-showall`, `d-dark-home-clone`, `d-dark-empty-home`, `d-light-home`, `m-dark-home`.

- **V.** Heading is 22px and the composer is about 500px wide; the composer does not carry the page, and the bold big-heading composer of the taste rules is absent.
- **V/F.** The composer footer is six pickers (Auto, Select model, Worktree, Computer, Permissions, Goal) that wrap to two rows, plus four icons (`Gallery.tsx:707-830`). The first screen asks for many choices.
- **F. Options popover clipped (F7).** "Options" opens "Models & options", which is cut off at the bottom of the viewport and overlaps the recent cards (`d-dark-home-options`).
- **V.** A mode strip (New project, Clone, "New run in X") sits above a heading that changes with the mode.
- **V/C.** A muted path line (`/tmp/…/auto-named-from-prompt`), "Approvals off" text and a "Choose providers" link appear under the composer.
- **V.** The five-card recipe grid ("Start from a recipe") pushes recent runs below the fold at 900px tall.
- **C.** Three ways to view the same runs: strip, board, "Show all" popup (`RunKanbanBoard`, `ShowAll`).
- **V.** "Needs you" rail uses `needs-pill` (`Gallery.tsx:994`).
- **V. Mobile.** The pickers stack into five full-width rows and take over half the screen (`m-dark-home`).

### 1.5 New run (`pages/NewRun.tsx`, 637 lines)

- **C. Duplicate.** Visually the same composer as Home with a different heading (`d-dark-new-run`); "Models & options" repeated (`NewRun.tsx:588`).

### 1.6 Run view (`pages/RunView.tsx` 2136 lines, `run/*` about 9,000 lines)

Shots: `d-dark-run-bookshop`, `d-dark-run-lens-mission`, `-swarm`, `-review`, `-telemetry`, `d-dark-run-panel-diff`, `-preview`, `-terminal`, `d-dark-run-inspect`, `d-dark-split`, `m-dark-run-bookshop`, `m-dark-run-swarm`, `m-dark-run-review`.

- **V. Four control rows above the content.** Header, lens bar, phase stepper, stream filters (`d-dark-run-bookshop`). The header carries many actions (`flow-top-actions`): VS Code, Preview, link, panel toggle, Undo.
- **V/F. Empty panel open by default.** The right panel is open at 447px beside a 730px thread and shows "Pick a file from the tree" until the user acts. It halves the thread.
- **V. Mission graph clipped by the panel** (`d-dark-run-lens-mission`).
- **F/C. Review lens crowded.** Ten actions in two rows (Unified/Split, Blast, Split Preview, AI Review, Sync PR CI, Watch PR, Fork, Undo Merge, Stack PRs, Deploy) before any diff (`d-dark-run-lens-review`).
- **F. Diff counts `.flow/` machine files (F8).** The panel's Diff lists files under `.flow/` as diff files (a README turned into a JSON node tree), and the Review lens counts them in "17 files, +280" when the real change is a handful of source files (`d-dark-run-panel-diff`, `d-dark-run-lens-review`).
- **F. Swarm lens empty on a normal run (F9).** An empty "Spawn worker" form and a "Shared Message Board, 0 posts" (`d-dark-run-lens-swarm`).
- **V. Telemetry KPI grid** leaves an orphan card on the second row (`d-dark-run-lens-telemetry`).
- **C. Lenses overlap.** Five lenses (Mission, Stream, Swarm, Review, Telemetry) and five panel tabs (Files, Diff, Preview, Computer, Terminal); Mission and Swarm both show the agents, Review and the panel's Diff both show changes, Telemetry mixes cost and checkpoints. Number keys 1 to 5 switch lenses (`RunView.tsx:966-990`).
- **V.** Metadata pills in Mission, Swarm and Telemetry (`studio-pill`, `dag-mini-pill`), `lens-badge` counts.
- **V. Mobile.** The stream is readable and the composer docks, but the header's action rows and lens bar clip (`m-dark-run-review`).

### 1.7 Subagent view (`pages/SubagentView.tsx`, 331 lines)

- Not captured as a full page. The fixture's "Inspect" side drawer is the nearest observed analogue (`d-dark-run-inspect`).
- **V.** `agent-subagent-pill` for kind and isolation (`run/Flow.tsx:1302-1303`).

### 1.8 Race (`pages/Race.tsx`, 187 lines)

- Not captured. **F.** Loading is a bare paragraph (`Race.tsx:97`). F18: the fixture has no seeded race.

### 1.9 Reviews (`pages/Reviews.tsx`, 503 lines)

- The list page has a clear header, a Reviews/Issues toggle, a "New review" button and a good empty state (`d-dark-reviews`).
- **F.** In the simulated failure, the error banner says "cannot reach the daemon", which is generic (`d-dark-error-reviews`).
- **V.** The review page uses `review-risk-pill` for risk.
- **C.** Review content overlaps the run's Review lens (unit-grouped diff with a "Change-stack tour" rail: All layers, Contracts, Core, UI, Config).

### 1.10 Shared run (`pages/SharedRun.tsx`, 165 lines)

- Not captured. F18: no share link seeded in the fixture.

### 1.11 Files (`pages/Files.tsx`, `files/*`)

- **V/F.** The run's Files tab is a filter box, a tree and an empty "Pick a file" area that fills the panel's lower half (`d-dark-run-bookshop`). The same component drives the Files page (`d-dark-files-open`).

### 1.12 Bots directory (`pages/Bots.tsx`, 329 lines)

Shots: `d-dark-bots`, `m-dark-bots`, `d-dark-bot-editor`.

- **V. Hue and glow.** Glossy blue 3D heads on each bot card, and a per-bot color glow (`--bot-glow`, `pages/Bots.tsx:131-200`). The bot editor has a 12-color swatch row including pink, red, orange, yellow, green, blue and purple (`d-dark-bot-editor`).
- **V/C. Two visual treatments.** The default bot is a wide hero card (3D bust, one sentence, Chat and Customize) while other bots are a grid of cards with a Chat button and edit and delete glyphs.
- **F. No state shown.** No working, waiting or last-run state appears on any bot.
- **F. Permanent skeleton on error (F3).** Blocking `/api/bots` leaves the page on a skeleton with "Loading view…" and no error (`d-dark-error-bots`); `Bots.tsx` only toasts.
- **F. Duplicate names accepted (F17).** No uniqueness check or hint.
- **C. Two creation paths of equal weight.** A "Describe a new bot" prompt bar with a grey "New bot" button, and a white "Form setup" button in the header.
- **V. Mobile.** The hero card alone fills most of the phone screen (`m-dark-bots`).

### 1.13 Bot chat and Computer (`components/AssistantWorkspace.tsx`, 3309 lines)

Shots: `d-dark-bot-chat`, `d-dark-bot-inspector-screen`, `-canvas`, `-memory`, `-routines`, `d-dark-computer`, `m-dark-bot-chat`, `m-dark-bot-chat-2`.

- **Fixed · F15.** Original finding — The chat header carries a back arrow, the name, "5 linked", a Computer On/Off switch, four text buttons (Screen, Canvas, Memory, Routines) and three glyphs. Clicking Screen opens a right inspector whose tab strip repeats the same names (Screen, Canvas, Pages, Tasks, Memory, Routines) (`d-dark-bot-inspector-screen`).
- **V/F. Raw missing-tool text.** With Computer off, the Screen inspector is mostly a dashed "Turn Computer On" box and a list of missing desktop tools (`xdotool` and others, "install: sudo apt install …") shown as raw text.
- **C. Eight drawer tabs.** Screen, Canvas, Pages, Tasks, Memory, Routines, Settings, Logs (`AssistantWorkspace.tsx:2713-2790`); Settings and Routines duplicate other pages.
- **Fixed · Removed the second mode.** Original finding — `bots` and `computer` modes in one 3,309-line file.
- **Fixed · F14.** Original finding — `/computer` and `/bots?bot=taskmaster-pa` render the same workspace with different thread lists (`Computer.tsx`, `Bots.tsx`).
- **C. Harness and model side by side.** The composer shows "Claude Code" next to "Sonnet 5.5" without saying which is which (`d-dark-bot-inspector-screen`).
- **F. Wake word wired in one component (F2).** Present in `AssistantWorkspace.tsx` (`wake_word`, lines 748-756), `ComputerSettingsPanel.tsx:415-420` and `voiceRouting.ts`; absent from `Orb.tsx`, the Home and run composers, and the mobile app.
- **Fixed · F12.** Original finding — Cards and watch runs are rendered inside the bot chat and drawer (`AssistantWorkspace.tsx:432-446`, `2636`, `2903`); no cross-bot view. Mobile `BotsScreen` not verified.
- **F. Voice dropped mid-job.** `docs/voice-assistant-plan.md` records that `onTranscript` calls `sendPrompt`, which returns early while a job is running, so spoken turns are dropped mid-job; only the final reply is spoken. (Source-only, from the voice plan.)

### 1.14 Routines (`pages/Routines.tsx`, 327 lines; `ComputerRoutinesPanel.tsx`, 700)

Shots: `d-dark-routines`, `-project-schedules`, `-workflows-webhooks`, `-saved-macros`, `-computer-settings`, `m-dark-routines`.

- **Fixed · list first.** Saved routines appear immediately. New routine and Edit open a focused form. Cancel returns focus to New routine.
- **Fixed · F13.** Trigger offers Feed watch and File change separately. Feed watches support multiple public feeds, bot ownership, filtering, preview, output selection and per-watch scan history.
- **Fixed · navigation.** Four destinations have stable URLs and use a single selector at phone widths. Removed the duplicate Computer settings panel. Old links open Settings → Computer.
- **Fixed · heading and execution controls.** The page is called Routines. Removed the extra Back to Bots button. Desktop choice and notifications live under Execution settings.
- **Partial · history.** Feed scans show time, outcome, items scanned and new items. A single history across routine kinds is outstanding.

### 1.15 Knowledge (`pages/Knowledge.tsx` 502, plus Dictionary, Errorography, Skills)

Shots: `d-dark-knowledge`, `-policy-as-code`, `-rules-pack`, `-dictionary`, `-errorography`, `-skills`, `d-dark-skills`.

- **V.** "Git churn hotspots" bars are an orange-to-pink gradient (`d-dark-knowledge`).
- **C. Duplicated destinations.** Dictionary, Errorography and Skills are sidebar entries and also tabs inside the Knowledge hub (`Knowledge.tsx:454`).
- **C. Naming.** Tab and sidebar say "Errorography"; the page title says "Mistakes" (`pages/Errorography.tsx:14`). Hub title is "Knowledge Hub".
- **V.** The sidebar Knowledge group is clipped (`d-dark-knowledge`, left edge).
- **V.** `studio-pill` token counts.

### 1.16 Models, Devices and Connectors

Shots: `d-dark-connect`, `d-dark-connect-full`, `d-dark-providers-loaded`, `d-dark-settings-tools-full`, `m-dark-connect`.

- **Fixed · F4.** Original finding — Provider cards stay on "Checking…" and show raw strings such as "codex catalog is not JSON" and "opencode timed out after 20s"; the Runtimes skeleton persists (`d-dark-providers-loaded`).
- **Partially fixed.** Models now lists providers in rows. The original profile layout still needs work at larger counts — "Multi-Instance & Local Provider Profiles" is a long monospaced block with 10+ rows.
- **Fixed · 679a840.** Replaced the uneven grid with ordered sections. Device pairing and revocation come first. Network failure preserves the pairing name and offers retry. The client format buttons wrap on narrow phones.
- **Fixed · F11.** Removed personal names from the owner and device prompts.
- **Fixed · navigation.** Devices manages phone relay and outside agents. Connectors owns the service catalog, custom servers and per-tool permissions. Models owns providers. Settings can still find these destinations.
- **Fixed · F1.** The typed client accepts stdio, HTTP and legacy SSE. The two-endpoint SSE fixture covers discovery and invocation.
- **Partial · service connections.** See §4.13 progress above for external account and native testing limits.

### 1.17 Settings (`pages/Settings.tsx` 2015, `settings/OpsPanels.tsx`, `ComputerSettingsPanel.tsx`, `UserMemoryPanel.tsx`)

Shots: `d-dark-settings`, `d-dark-settings-agents|computer|memory|connection|tools|operations|appearance|alerts|help`, `d-dark-settings-tools-full`, `d-dark-settings-agents-full`, `m-dark-settings`.

- Fixed in a4c09e1 · **V. Two stacked nav lists.** A left rail of nine categories (Agents, Computer, Memory, Connection, Tools, Operations, Appearance, Alerts, Keybindings; `Settings.tsx:59-165`) plus an "On this page" list under it, in a narrow column.
- Fixed in a4c09e1 · **F/C. Agents tab very long (F16).** 3,097px tall with 11 sections, starting with an unrelated "Updates" block and "Local computer use" (`d-dark-settings`).
- **V.** Content cards have inconsistent widths (280 to 530px). Muted 12px hints are hard to read. The tool-detection list is dense two-column text (`d-dark-settings-tools-full`).
- **C.** Preference and system administration are mixed; "Appearance" is sixth of nine.
- Fixed in a4c09e1 · **F. Mobile.** The categories take a full screen before any setting appears (`m-dark-settings`).
- **C.** Some topics also live elsewhere: Computer & Routines, MCP, Supabase, Scheduled runs (Settings > Operations).

### 1.18 Orb (`pages/Orb.tsx`, 359 lines)

- **V.** Opened in a normal window: a logo in a rounded tile, a title "Taskmaster" with a dot, and a one-line "Ask anything…" bar; small controls at top right are nearly invisible (`d-dark-orb`).
- **V.** Surface is `#0E0E10`, not the app black.
- **F.** No visible mic or state text in this view. Wake word not wired (F2). `orb-mood-pill` in code.

### 1.19 Phone pairing (`App.tsx:271`), 404, loaders, terminal

- Phone pairing is a plain card (`d-dark-phone`, `m-dark-phone`); the mobile-width page overflows because of the title bar.
- **V.** 404 is an unstyled heading and a link (`d-dark-notfound`, `App.tsx:344`).
- Terminal drawer not captured.

### 1.20 Mobile app (`mobile/`)

Source-only; not run.

- **V.** Five text-only bottom tabs (Bots, Runs with an approval count in the label, Issues, Files, Machines; `mobile/App.tsx:375-410`); header with brand, subline and a rounded "switch machine" pill; system fonts.
- **V.** `#09090B` base with green, amber and red for status, diff colors in cards (`mobile/src/theme.ts`).
- **F.** Per-screen loading and error handling written ad hoc (F19: different tokens, status colors and tab set from the web app).

### 1.21 Public site (`site/build.mjs`, `site/src/site.css`)

Source-only; not captured. Ubuntu Mono, black, same token names as the app. The install block is the last section.

### 1.22 Functional and coherence defects index (F1 to F20)

| # | Item | Evidence |
|---|---|---|
| F1 ✓ | `main` fails type-checking: MCP upsert body type allows only stdio or http, but the UI and daemon have a legacy SSE transport | `web/src/api.ts:2864`; `settings/OpsPanels.tsx:253,319` |
| F2 ✓ | Wake word wired across Orb, Home/Run composers, bot chat and mobile | `7f41097` (`Orb.tsx`, `DictateButton.tsx`, `AssistantWorkspace.tsx`, `mobile/src/screens/BotsScreen.tsx`) |
| F3 ✓ | Failed bots request leaves a permanent skeleton | `d-dark-error-bots`; `pages/Bots.tsx` only toasts |
| F4 | Fixed · Provider checks time out and recover independently | 5b13679 |
| F5 ✓ | Workspace tabs accumulate without limit and show on phones | `d-dark-tab-pileup`, `m-dark-bots` |
| F6 ✓ | Title bar overflows 390px by 170 to 230px; breadcrumb collapses to one letter | measured; `m-dark-bots`, `m-dark-settings` |
| F7 ✓ | "Models & options" popover clipped by the viewport and covers cards | `d-dark-home-options` |
| F8 ✓ | Diff includes machine files under `.flow/` as if source | `d-dark-run-panel-diff`, `d-dark-run-lens-review` |
| F9 ✓ | Swarm lens is an empty form on normal runs | `d-dark-run-lens-swarm` |
| F10 ✓ | Sidebar nav region clips rows when groups are expanded | `d-dark-knowledge`, `d-dark-providers-loaded` |
| F11 ✓ | Two placeholders contain a person's name | `d-dark-connect` |
| F12 | Fixed · Inbox brings decisions and watch scans together across bots | 78c8f65, 57423e5 |
| F13 ✓ | File change and Feed watch have distinct triggers and editors. Remaining §4.12 work is tracked above. | `ComputerRoutinesPanel.tsx`, `FeedWatchFields.tsx` |
| F14 | Fixed · Computer shortcuts resolve to Bots | 6d8a53e |
| F15 | Fixed · One Tools selector for all bot panels | 467234a |
| F16 | Fixed · Agents, Permissions, Computer and Help each own their settings | a4c09e1 |
| F17 ✓ | Bots can be created with a duplicate name; no uniqueness hint | seeding duplicates were accepted |
| F18 ✓ | Race and Shared run pages could not be exercised; no screenshots, no fixture seeds | n/a |
| F19 ✓ | Mobile parity aligned in code (shared monochrome palette, Inbox, scoped relay lists/approvals, archived/snoozed, routines/watches, wake word, bounded preview polling); physical devices unverified | `af0ea2c`, `ee09ec9`, `d72c488`, `7f41097` |
| F20 ✓ | Automated F20 taste guard enforces monochrome, pill-free, tile-free and zero-overflow across 14 routes at 1440px, 390px and 320px | `544d997`, `67fd5de`, `4a44400`, `web/e2e/taste-guard.spec.ts` |

---

## 2. Components and features inventory

For each page or area: what exists, what it must support (data shown, actions, states the backend exposes), and what the bots, watches, connectors and voice plans require but is missing. This describes function only.

### 2.1 Routes and shell

| Route | Component | File | Lines |
|---|---|---|---|
| `/`, `/runs`, `/pair` | Gallery (Home) | `pages/Gallery.tsx` | 1112 |
| `/runs/new` | NewRun | `pages/NewRun.tsx` | 637 |
| `/runs/:id` | RunView | `pages/RunView.tsx` | 2136 |
| `/runs/:id/subagents/:subId` | RunSubagentView | `pages/SubagentView.tsx` | 331 |
| `/bots` | Bots directory; with `?bot=` an AssistantWorkspace chat | `pages/Bots.tsx` | 329 |
| `/bots/subagents/:sessionId/:agentId` | BotSubagentView | `pages/SubagentView.tsx` | |
| `/computer` | AssistantWorkspace in computer mode | `pages/Computer.tsx`, `components/AssistantWorkspace.tsx` | 3309 |
| `/routines` | Routines | `pages/Routines.tsx` | 327 |
| `/files` | Files | `pages/Files.tsx`, `files/FilesPanel.tsx` | |
| `/reviews`, `/reviews/:id` | Reviews, ReviewView | `pages/Reviews.tsx` | 503 |
| `/races/:id` | RacePage | `pages/Race.tsx` | 187 |
| `/knowledge` | Knowledge hub | `pages/Knowledge.tsx` | 502 |
| `/dictionary`, `/errorography`, `/skills` | Dictionary, Errorography ("Mistakes"), Skills | `pages/*.tsx` | 437 for Skills |
| `/providers` | Providers | `pages/Providers.tsx` | 781 |
| `/connect` | Connect | `pages/Connect.tsx` | 1281 |
| `/settings` | Settings (9 categories) | `pages/Settings.tsx`, `settings/OpsPanels.tsx` | 2015 and 1275 |
| `/phone` | PhonePairPage | `App.tsx:271` | |
| `/orb` | OrbCompanion, a separate window with no shell | `pages/Orb.tsx` | 359 |
| shared run link | SharedRun | `pages/SharedRun.tsx` | 165 |
| signed out | SignIn | `pages/SignIn.tsx` | 303 |
| anything else | inline "Nothing here" | `App.tsx:344` | |

Routes are matched by hand in `Screen` (`App.tsx:322-352`) with the History API router (`router.tsx`). The daemon serves `index.html` for any non-file path. Card-to-run route changes use a view transition (`router.tsx`).

Shell pieces and what they support:
- **TitleBar** (`shell/TitleBar.tsx`): crumbs, project switch, token counter, Approvals off dropdown, Launch server, Notifications, Usage, split, terminal, theme, window controls.
- **Sidebar** (inside `App.tsx`): SideBots, nav groups, Studio/Focused toggle, RunList (`shell/VirtualRunList.tsx`, virtualized after 60 rows), SideFooter (orb, settings, provider usage), "Show archived" checkbox.
- **Workspace tab bar** (`App.tsx:1700`), shown with more than one tab; **SplitWorkspace** (`shell/SplitWorkspace.tsx`, resizable panes).
- **QuickTerminal** (`terminal/QuickTerminal.tsx`, `Xterm.tsx`, `theme.ts`): bottom drawer, resizable, tabbed sessions.
- **Palette** (`palette.tsx`, cmdk): projects, runs, in-run search hits, pages of the run, files, skills, commands; ">" and "/" for commands; a second page for switching a role's provider. Commands (`commands.ts`) are grouped Go, Run, Panel, Agent, Connect, Mode.
- **Shortcuts** sheet (`shell/Shortcuts.tsx`) on `?`.
- Overlays (`overlay.tsx`): toasts with undo, context menu, confirm dialog, sheet. Connection banner (`shell/Connection.tsx`). Global popups for handoffs and interactions. Notifications and usage controls (`NotificationsControl`, `UsageControl`, `UsagePopover`).
- Mobile web: sidebar becomes a drawer under 900px, plus a 4-item bottom bar.

### 2.2 Sign-in and pairing

- Sign-in: pairing code form, login creation, daemon address with "change", unreachable error with retry.
- Phone pairing page (`/phone`): deep link `taskmaster://pair`, copy pairing link, links to Connect.

### 2.3 Home (`pages/Gallery.tsx`)

Exists: mode strip (New project, Clone, "New run in X"); composer (`composer.tsx`) with attachments, skills and commands, dictate button, issue-link bar; pickers for mode (`ModePicker`), provider and workers (`ProviderPicker`), workspace, computer access, permission and goal (`RunOptions`); "Options"/"Models & options" section; "Choose providers" (`RoleDeck`, seat choice in `rolechoice.ts`); clone form; starter recipes (`StarterRecipes`); "Needs you" rail; recent runs strip or board (`RunKanbanBoard`); "Show all" popup; archive checkbox; provider setup (`ProviderSetup`) when nothing is installed.

Data: `RunSummary` list with phase, cost, age, merged state; daemon cards for other daemons; project name.
Actions: start a project or run, clone a repo, open a run, pin, archive, switch view, open all runs.
States: loading skeleton, empty ("No runs in X yet", with "Start run in X" and "Import from Git"), error banners.
Required: the home composer keeps a big heading and a large input with a model selector and send (a stated constraint of the owner); recent cards in dark mode stay small with no accent border or tint.

### 2.4 New run (`pages/NewRun.tsx`)

Composer scoped to the open project; same pickers and "Models & options".

### 2.5 Run view (`pages/RunView.tsx`, `run/*`)

Header: run title and status ("Merged into master", "Done", `+280`), Undo merge, branch and hash, permission mode, VS Code, Preview, copy link, side-panel toggle.
Lenses: **Mission** (plan DAG of contracts and units, with state, diff stats, node focus drawer with steer, restart, diff), **Stream** (Flow: request, Master plan, per-agent rows with live headline, tasks list, Inspect), **Swarm** (spawn parallel worktree workers, roster with state, cost, diffs; shared message board), **Review** (unit-grouped diff, inline review comments routed to the owning worker, AI review, Draft PR, Sync PR CI, Watch PR, Fork, Undo Merge, Stack PRs, Deploy, change-stack tour), **Telemetry** (cache hit rate, total spend, agent time, total tokens, token cache economics bar, parallel waterfall, checkpoints with fork, flight-recorder bundle export).
Side panel tabs: Files, Diff, Preview (browser, screenshots, desktop/mobile/before/visual diff), Computer, Terminal (`run/Tabs.tsx`).
Other pieces: approval dock, tool approvals, limit notices, steer/queue composer (`RunView.tsx:1923`), milestones, tokens, web sources, MCP app frame, interaction cards.
States: planning, working, waiting on you (approvals, interactions), done (merged or not), failed, cancelled, snoozed, archived; `needs_you`, `pending_approvals`, `pending_interactions`, `limit`, `budget_guard` in the run detail.
Actions: pause, cancel, steer, queue, approve, deny, merge, undo merge, open PR, fork, share link, archive.

### 2.6 Subagent view (`pages/SubagentView.tsx`)

Dedicated page for a run subagent (`/runs/:id/subagents/:subId`) and a bot subagent (`/bots/subagents/:sessionId/:agentId`), reached from inline subagent links. Shows title, kind, isolation, the agent's thread; loading and error states.

### 2.7 Race (`pages/Race.tsx`)

Side-by-side comparison of providers that ran the same request on their own branches: checks, diff, cost, preview; merging one removes the others.

### 2.8 Reviews and shared runs

- Reviews (`pages/Reviews.tsx`): "Reviews & Issues" with a Reviews/Issues toggle, review list, issues list, "New review" form (reviewer at a repository, branch or pull request, dual-harness verification). Review page: risk summary, findings, report.
- Shared run (`pages/SharedRun.tsx`): public read-only summary, changes, feedback and questions (comments).

### 2.9 Files (`pages/Files.tsx`, `files/*`)

Tree, filter, breadcrumbs, code view with highlight, rich file view, zip reader, line comments and suggestions, diff view. Same `FilesPanel` used as the run panel's Files tab.

### 2.10 Bots directory (`pages/Bots.tsx`, `components/BotEditorModal.tsx`)

Data: `Bot` (`api.ts:3655`): id, name, tagline, description, avatar, model_3d, colors, category, builtin, pinned, harness, model, desktop_mode, greeting, instructions, capabilities, skills, custom_mcps, voice, auto_speak, starters, onboarding, created_at, updated_at. Capabilities: computer, browser, meet, docs, memory, routines, web, code, team.
Actions (API): list, create, update, clone, pin, reset, delete, converse (create from a description) (`api.ts:2374-2436`).
Exists: search, "Form setup", conversational prompt bar, hero for the default bot, grid of cards, editor modal (name, avatar shape, color, instructions, finish, model).
States: loading text, empty text with "New bot", error toast.
Required by the bots plan (`docs/bots-end-goal-plan.md`): default bot "Taskmaster" always exists and cannot be deleted; other bots are created by conversation; the bot's capabilities determine computer access.

### 2.11 Bot chat and Computer (`components/AssistantWorkspace.tsx`)

Exists: thread of turns with reasoning boxes, trail lists, inline screenshots, subagent links; job cards with milestones (`BotJobCard.tsx`, `botJob.ts`); handoff handling; composer with attach, mic, speaker, screen glyphs, harness and model selectors; drawer tabs Screen, Canvas (`MuseCanvasPanel`), Pages, Tasks, Memory, Routines, Settings, Logs; card stack (`bot-card-stack`, `BotCardView`); watch runs list; page view; computer screen, capture, live feed, window list, OS shortcuts, quick browser.
Data: `ComputerSession` turns, `ComputerSessionSummary` threads, `BotCard`, `BotPage`, `BotTask`, `WatchRun`, computer status and capabilities.
Bot cards (already in the backend, `crates/tm-daemon/src/bot_cards.rs`): kinds `question`, `draft`, `offer`, `result`, `connect`, `team`; status `open`, `answered`, `expired`, `cancelled`; options, multi, allow_custom, allow_skip; answered_by tap, voice or typed (`api.ts:3698-3712`). Routes: list cards, answer, send a draft (`api.ts:2382-2411`).
Required by the bots plan but not fully present in the UI:
- Drafts: outbound message held for approval; Send, Edit, Discard; sending requires explicit approval of the exact text; drafts are generic over every MCP connector the bot has.
- Offers: proposed routine or watch; Set up, Not now, Change schedule.
- Questions: onboarding and clarifying questions with options, custom text, Skip.
- Connect cards: offered when a first task needs a connector that is not connected.
- Result cards pointing to a Page; team cards for bot-to-bot messages, collapsed by default.
- Pages produced by bots: private, local only; not pasted into chat.
- Phone and laptop exchange text through Supabase (`tm_bot_messages`), with local Wi-Fi as a fast path.
- Voice: states idle, listening, processing, speaking; push-to-talk; voice send is a user setting (default tap-to-send; voice may create and edit drafts, not send them); optional local wake word.

### 2.12 Routines (`pages/Routines.tsx`, `ComputerRoutinesPanel.tsx`)

Routines has Tasks and watches, Project schedules, Workflows and Saved macros. The editor supports one-time tasks, recurring schedules, webhooks, file changes and feed watches. The daemon stores the watch on the routine and exposes history per bot and routine. Preview uses the daemon’s feed filter without launching a model. See §06 for the remaining §4.12 requirements.

### 2.13 Needs-me items (no single surface today)

Sources: run approvals (`ApprovalDock`, `ToolApprovals`, `/api/approvals`), run interactions and secret requests (`RunInteractionPopup`, `/api/interactions`), computer handoffs (`ComputerInterventionPopup`, `HumanHandoff`), bot cards (drafts, offers, questions, connect, team), sidebar "Needs you", Home "Needs you" rail. The bots plan describes these as items a human must decide.

### 2.14 Knowledge (`pages/Knowledge.tsx`, Dictionary, Errorography, Skills)

Hub tabs: Codebase Atlas (stat cards, language composition, module clusters, architectural import hubs, git churn hotspots, rebuild), Policy-as-Code (deny/protect globs, allowed and denied fetch hosts, cost caps, secret redaction literals, cross-family review toggle, rendered TOML preview, commit and save), Rules & Pack (context pack with token estimate and copy), Dictionary, Errorography, Skills. Dictionary: searchable term list. Mistakes: recorded mistakes. Skills: store with search, scope filters (All, Universal, Machine, Project), check for updates, plugins.

### 2.15 Providers, Connect, MCP

- Providers (`pages/Providers.tsx`): provider cards (Claude Code, Grok Build, Antigravity, Codex, OpenCode, OpenRouter) with sign-in, checks, model and command counts; runtimes (Node, Git and others); multi-instance and local provider profiles (Anthropic, OpenAI, Google Gemini, Ollama, LM Studio, vLLM, DeepSeek, Groq, xAI, Azure, AWS Bedrock and others) with probe.
- Connect (`pages/Connect.tsx`): reach strip (this computer, LAN, Tailscale), direct remote login (username, password, optional public URL), pair a device (one-time link and QR), cloud relay (Supabase: project URL, publishable key, secret key, laptop name), devices (name, kind, scopes, rename, revoke), outside agents (MCP token and setup), other machines (add by pairing link), integrations (GitHub, chat and automation bridges).
- MCP servers (`settings/OpsPanels.tsx:249-887`, Settings > Tools): user MCP servers, transports stdio, http, sse; curated presets (`api.mcpPresets`, `/api/mcp/presets`) with categories and secret env keys; per-tool read versus outbound toggle (unknown is drafted by default); MCP app view.
- Required by the bots plan (4.13): built-in connector catalog (X, Gmail; Docs, Drive, Notion, GitHub; Supabase, Neon, Vercel, Render; finance; Calendar, Slack, Linear as proposals); custom MCP by Streamable HTTP or stdio with secrets in the vault; tools from unknown servers treated as outbound until marked read-only; per-bot connector lists (`custom_mcps`, `"*"` for all); health states connected, needs sign-in, unreachable; phone sees only status (name, account, state, which bots have it enabled), never secrets; connecting happens on the laptop.

### 2.16 Settings (`pages/Settings.tsx`, `settings/*`)

Categories and sections (`Settings.tsx:59-165`):
- Agents: Providers for each role, Tool approvals, Agent time limit, Settling runs, Labs, Mid-tier checker, Code Mode, Worker sandbox, Web access, True RSI, Telemetry; plus an Updates block and "Local computer use" observed at the top.
- Computer: Computer & Routines (`ComputerSettingsPanel`: dedicated models, desktop safety, presentations, routines, optional wake word).
- Memory: Personal User Memory (`UserMemoryPanel`, categories, pinned).
- Connection: Account, Daemon address, Project path, Commons.
- Tools: Editor, Search endpoint, Source control, User MCP servers, Logs, Settings file.
- Operations: Model scorecard, Scheduled runs, Remote mesh, Spend, GC & egress (`OpsPanels`).
- Appearance: Chat, Motion, Density, Theme, Text size, Diff layout, Personal Assistant & Bots (`ThemeEditorPanel`).
- Alerts: Notifications, Daemon webhooks, Sound.
- Keybindings.
Settings search ("Find a setting…"), `#section` anchors, `?tab=` selection.

### 2.17 Orb (`pages/Orb.tsx`)

Floating companion window: logo, title, "Ask anything…" input, mood states idle, listening, thinking, speaking, waiting on you (`BotMood`), voice phase.

### 2.18 Mobile app (`mobile/`)

Source-only. Tabs: Bots, Runs (approval count in the label), Issues, Files, Machines (`mobile/App.tsx:37`). Screens: Pair, Machines, Runs, RunDetail, Files, Issues, Bots, Preview, PageReader. Features: 3-tier connection (LAN/Tailscale, Supabase Realtime, durable command queue), laptop and Oracle VM switcher with lid-close failover, lock-screen notifications with Approve/Deny and Retry/Stop, push-to-talk voice steering grounded in repository symbols, layer-ordered diff cards (`DiffCardView`), live preview with touch design mode. Voice phases in `BotsScreen`: idle, listening, processing, speaking. Missing for the plans: bot cards, Inbox, wake word, shared tokens (F19).

### 2.19 Public site (`site/build.mjs`, `site/src/site.css`)

Generated landing page (hero, studio, computer, replay, providers, measured numbers, install) and releases page. Releases are read at build time. Benchmark numbers come only from measured results.

### 2.20 Voice

Web: `voice.ts`, `voiceRouting.ts`, `DictateButton`, `ReadAloudButton`, bot composer mic and speaker, Orb, optional wake word setting. Mobile: `mobile/src/voice/*` (localSpeech, steering, symbolGrounding, voiceRouting), local voice module for Android. Plan: `docs/voice-assistant-plan.md` (free local voice; text-only between phone and laptop).

---

## 3. Coherence issues

### 3.1 Core objects and their relationships, as they exist

```
Project ── a folder or repository the daemon works in
   ├── Run ───────── one piece of coding work: plan → plan units → agents → changes → merge
   │     ├── Plan has units (called "pages" in the plan; "units" in the Mission view)
   │     ├── Agents work on units (roles: Master, Worker, Reviewer, Verifier; also "Mid")
   │     └── Changes are reviewed (Review) and shipped (merge, PR, deploy)
   └── Knowledge ── Atlas, Rules, Dictionary, Mistakes, Skills

Bot ───────── an assistant with instructions, memory and connectors; the default bot is "Taskmaster"
   ├── Chat (turn chain of ComputerSession)      Computer access is a bot capability
   ├── Pages   documents a bot produced
   ├── Tasks   work items a bot is doing
   └── Memory  one global store shared by all bots

Routine ───── something that starts work on a schedule or trigger
   kinds today: Future task (once), Routine (cron), Webhook, Watch (file path)

Connector ─── access to an outside service (MCP servers; presets)
Model ─────── an engine agents run on (called Provider and harness)
Device ────── a phone or another machine paired to this daemon
Needs-me item ─ approval, draft, offer, question, help request, secret request
```

Relationships observed: a Run belongs to a Project; a Bot owns chats, pages, tasks and has connectors (`custom_mcps`) and a harness and model; a Routine belongs to Computer, a project or a bot; a needs-me item points at the run or bot that raised it; connectors and models are shared across bots and runs.

Conflicts:
- Runs and bots are separate trees in the sidebar, with separate thread concepts (run thread versus bot chat) and different words for the same idea ("run", "job", "session", "turn", "thread").
- Computer is both a page (`/computer`), a bot capability, a drawer tab, a permission and a setting.
- Routines are split across the Routines page, Settings > Operations and Settings > Computer.
- Knowledge has four sidebar entries and a hub that embeds three of them.

### 3.2 Duplicated or overlapping features

| Job | Where it exists today |
|---|---|
| Choose a model | Home "Select model" picker; Home "Models & options"; Run "Switch"; Settings "Providers for each role"; Providers page; palette "Switch a role's provider…" (6 places) |
| See usage and limits | Title bar "Usage" and sidebar footer "Provider usage" (same component twice) |
| Review a diff | Run > Review lens; run panel > Diff tab; Reviews page; Files page changes |
| Schedules | Routines page (5 tabs); Settings > Operations "Scheduled runs"; Settings > Computer "Computer & Routines"; Routines > "Computer settings" tab; bot drawer "Routines" tab |
| MCP / connectors | Settings > Tools "User MCP servers" (about 640 lines); Connect "Outside agents (MCP)"; Connect integrations card; bot editor `custom_mcps`; Supabase in Connect and in Settings |
| Skills | Skills page; Knowledge > Skills tab; composer `$` picker; palette group |
| Dictionary / Mistakes | Standalone pages and Knowledge tabs |
| Start a run | Home composer; New run page; sidebar "+"; palette "New run"; Home "New run in X" link |
| Open a bot | Sidebar bots list; Bots directory; palette; `/computer` |
| Needs-me signals | Sidebar pill; Home rail; global popups; chat card stack |
| Bot creation | Prompt bar; "Form setup" modal; Settings "Personal Assistant & Bots" |
| Voice input | Home composer dictate; bot composer mic and speaker; Orb; mobile push-to-talk; wake word |
| Navigation state | Workspace tab bar; sidebar run list; palette recents |
| List of runs | Sidebar list; Home strip; Home board; "Show all" popup |

### 3.3 Inconsistent names

| Words in use | Where | Conflict |
|---|---|---|
| Gallery (breadcrumb), Home (nav), "Start a new project" (heading) | `App.tsx:380`, nav | Three names for one page |
| Studio (sidebar group), Studio / Focused (mode), "Run Studio" (lens bar comment) | `App.tsx`, `RunView.tsx` | One word, three meanings |
| Errorography (nav and tab) and "Mistakes" (page title) | `pages/Errorography.tsx:14` | Same page, two names |
| Knowledge Hub / Knowledge / Atlas / Dictionary / Rules & Pack | `Knowledge.tsx` | Hub and sidebar label differ |
| Pages (plan pages), Pages (bot documents), Pages (web pages) | `RunView`, `AssistantWorkspace`, recipes | "Page" has three meanings; the Mission view says "units" |
| Worker (plan worker), Swarm worker, Agent, Subagent, Master, Mid | run pages, Settings | Several words for agents; Settings says "roles" |
| Provider, harness, runtime, CLI, model, profile | Providers page, composer | The composer shows "Claude Code" next to "Sonnet 5.5" |
| Computer (page, capability, drawer tab, permission, "Local computer use") | `/computer`, Settings > Computer | One word, many meanings |
| Taskmaster (bot name), "Chad PA" (code and ids, 28 mentions) | `AssistantWorkspace`, ids | Internal name differs from the product name |
| File change and Feed watch | `ComputerRoutinesPanel.tsx`, bots plan 4.12 | Resolved in c16a3b5 |
| Routine, Schedule, Scheduled run, Workflow, Webhook, Macro, Future task | Routines tabs, Settings > Operations | Several words for scheduled things |
| Connect, Connectors, MCP, Integrations, Outside agents, Bridges | `Connect.tsx`, `OpsPanels.tsx` | Three MCP directions under similar names |
| Run, Job, Session, Turn, Thread | run pages, bot chat | `BotJobCard`, "Job failed" and "session" |
| Needs you / Needs approval / Waiting / Handoff / Intervention / Draft ready | pills, popups | Several words for "waiting on a human" |
| Launch server (title bar) | `TitleBar` | Sounds like the daemon |
| Approvals off (title bar and Home) / Permissions / Tool approvals / permission mode | various | Several words for one setting |

---

## 4. Standing constraints

- Dark mode is monochrome, with no hue accents (no pink, no yellow or ember).
- Icons are bare glyphs with no tile backgrounds.
- Status text such as Planning, Working and Waiting is plain text, never inside rounded pills.
- Home composer is bold: a big heading and a large input with a model selector and send.
- In dark mode, galleries and recent cards are smaller, with no accent border or tint.
- Do not copy wording from other products' interfaces (for example T3 Code or the reference assistant).

---

## 5. Shot index

All files are in `docs/ui-shots/`. Naming: `d-` desktop 1440x900, `m-` mobile web 390x844; `dark` or `light`; then the page or state. `contact-sheet.png` is a grid of twelve key dark desktop shots (home, new run, run, review lens, bots, bot chat, routines, knowledge, providers, settings, connect, palette).

- **Desktop dark, every route** (`d-dark-<route>`): home, new-run, run-bookshop, bots, bot-chat, computer, routines, files, knowledge, dictionary, errorography, reviews, providers, skills, settings, connect, phone, orb, notfound.
- **Mobile dark, every route** (`m-dark-<route>`): the same list, plus `m-dark-signin`, `m-dark-drawer`, `m-dark-palette`, `m-dark-run-swarm`, `m-dark-run-review`, `m-dark-bot-chat-2`.
- **Light, desktop**: `d-light-home`, `d-light-run-bookshop`, `d-light-bots`, `d-light-settings`, `d-light-connect`, `d-light-routines`, `d-light-palette`, `d-light-knowledge`.
- **Open states**: `d-dark-palette`, `-palette-query`, `-palette-commands`, `-shortcuts`, `-home-options`, `-home-model-picker`, `-home-board`, `-home-showall`, `-home-clone`, `-home-focused`, `-run-lens-mission`, `-run-lens-swarm`, `-run-lens-review`, `-run-lens-telemetry`, `-run-panel-diff`, `-run-panel-preview`, `-run-panel-terminal`, `-run-inspect`, `-split`, `-bot-inspector-screen`, `-bot-inspector-canvas`, `-bot-inspector-memory`, `-bot-inspector-routines`, `-bot-editor`, `-routines-project-schedules`, `-routines-workflows-webhooks`, `-routines-saved-macros`, `-routines-computer-settings`, `-knowledge-policy-as-code`, `-knowledge-rules-pack`, `-knowledge-dictionary`, `-knowledge-errorography`, `-knowledge-skills`, `-settings-agents`, `-settings-computer`, `-settings-memory`, `-settings-connection`, `-settings-tools`, `-settings-operations`, `-settings-appearance`, `-settings-alerts`, `-settings-help`, `-settings-tools-full`, `-settings-agents-full`, `-connect-full`, `-titlebar-launch`, `-titlebar-notifications`, `-tab-pileup`, `-providers-loaded`, `-files-open`, `-sidebar-click`.
- **Empty states** (fresh daemon): `d-dark-empty-home`, `-empty-reviews`, `-empty-routines`, `-empty-files`, `-empty-skills`, `-empty-dictionary`, `-empty-errorography`.
- **Error states** (API blocked): `d-dark-error-bots`, `-error-reviews`, `-error-providers`, `-error-skills`, `-error-dictionary`.
- **Sign-in**: `d-dark-signin`, `m-dark-signin`.

## December 19 follow-up

Checked the bot directory, Computer conversation, new-run composer, Inbox and Settings in Chrome with an isolated fixture at 375, 768 and 1280 pixels wide. At phone width the composer now groups secondary actions above a separate approval row. Connectors no longer highlights Devices. A link drag in the open navigation drawer used to cancel the swipe before it settled. The drawer now keeps the gesture until release.

The direct session list omitted the handoff that the phone used to decide whether to show a waiting request. Waiting rows now include the prompt and its ID. The global popup sends that ID with each reply, opens the specific conversation and omits screenshots, options and text entry for secret prompts. The run password prompt no longer takes focus from an editor when it appears.

These viewport checks cover the web client. They do not establish native iOS or Android behaviour.

### Computer and handoff checks

The phone and cloud chat use the session ID and handoff ID together. A newer request clears the previous input and invalidates any desktop image captured for the old request. A blocked step without choices offers **Return control to bot**. A secret prompt directs the user to the computer and disables chat submission for that request. A failed Chrome tab capture no longer substitutes a full desktop image.

Mobile logic tests cover status fields, handoff choices, image age and taps outside the image. Cloud browser tests cover opening an older session, recovering an unsent draft and responding to prompts through simulated direct and relay connections. Android and iOS exports check packaging. Physical-device input, OS permission dialogs and a deployed Supabase relay still need live verification.

The initial web entry grew from 99.09 to 99.48 kB of compressed JavaScript and from 90.25 to 90.66 kB of compressed CSS. These figures exclude lazy chunks.

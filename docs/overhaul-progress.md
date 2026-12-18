# Taskmaster overhaul · local milestone report

The baseline is `163a1c1`. All commits are local. The numbered directories contain real Chromium screenshots at 1440 × 900 and 390 × 844 from isolated projects. The phone column shows the web app. Inbox, Models, conversation history, subagent, attempt, tracker and review examples use scripted responses. Device testing is still due.

## Evidence

| Screen | Desktop | Phone |
|---|---|---|
| Sign in | [Desktop](ui-shots/01-setup/d-signin.png) | [Phone](ui-shots/01-setup/m-signin.png) |
| Connect | [Desktop](ui-shots/01-setup/d-connect.png) | [Phone](ui-shots/01-setup/m-connect.png) |
| Connection | [Desktop](ui-shots/01-setup/d-settings-connection.png) | [Phone](ui-shots/01-setup/m-settings-connection.png) |
| Tools | [Desktop](ui-shots/01-setup/d-settings-tools.png) | [Phone](ui-shots/01-setup/m-settings-tools.png) |
| Home | [Desktop](ui-shots/02-start/d-home.png) | [Phone](ui-shots/02-start/m-home.png) |
| Home in light mode | [Desktop](ui-shots/02-start/d-home-light.png) | [Phone](ui-shots/02-start/m-home-light.png) |
| Run options | [Desktop](ui-shots/02-start/d-home-Options.png) | [Phone](ui-shots/02-start/m-home-Options.png) |
| Current project | [Desktop](ui-shots/02-start/d-new.png) | [Phone](ui-shots/02-start/m-new.png) |
| Clone | [Desktop](ui-shots/02-start/d-clone.png) | [Phone](ui-shots/02-start/m-clone.png) |
| Missing page | [Desktop](ui-shots/02-start/d-missing.png) | [Phone](ui-shots/02-start/m-missing.png) |
| Race | [Desktop](ui-shots/03-runs/d-race.png) | [Phone](ui-shots/03-runs/m-race.png) |
| Shared run | [Desktop](ui-shots/03-runs/d-shared.png) | [Phone](ui-shots/03-runs/m-shared.png) |
| Bots | [Desktop](ui-shots/04-bots/d-bots.png) | [Phone](ui-shots/04-bots/m-bots.png) |
| Bots in light mode | [Desktop](ui-shots/04-bots/d-bots-light.png) | [Phone](ui-shots/04-bots/m-bots-light.png) |
| New bot | [Desktop](ui-shots/04-bots/d-editor.png) | [Phone](ui-shots/04-bots/m-editor.png) |
| Directory error | [Desktop](ui-shots/04-bots/d-boterror.png) | [Phone](ui-shots/04-bots/m-boterror.png) |
| Run activity | [Desktop](ui-shots/03-runs/d-run.png) | [Phone](ui-shots/03-runs/m-run.png) |
| Agents | [Desktop](ui-shots/03-runs/d-run-Agents.png) | [Phone](ui-shots/03-runs/m-run-Agents.png) |
| Plan | [Desktop](ui-shots/03-runs/d-run-Plan.png) | [Phone](ui-shots/03-runs/m-run-Plan.png) |
| Review | [Desktop](ui-shots/03-runs/d-run-Review.png) | [Phone](ui-shots/03-runs/m-run-Review.png) |
| Review tools | [Desktop](ui-shots/03-runs/d-review-tools.png) | [Phone](ui-shots/03-runs/m-review-tools.png) |
| Checkpoints | [Desktop](ui-shots/03-runs/d-checkpoints.png) | [Phone](ui-shots/03-runs/m-checkpoints.png) |
| Result | [Desktop](ui-shots/03-runs/d-summary.png) | [Phone](ui-shots/03-runs/m-summary.png) |
| Usage | [Desktop](ui-shots/03-runs/d-run-Usage.png) | [Phone](ui-shots/03-runs/m-run-Usage.png) |
| Run subagent | [Desktop](ui-shots/03-runs/d-subagent.png) | [Phone](ui-shots/03-runs/m-subagent.png) |
| Bot subagent | [Desktop](ui-shots/03-runs/d-botagent.png) | [Phone](ui-shots/03-runs/m-botagent.png) |
| Reviews | [Desktop](ui-shots/03-runs/d-reviews.png) | [Phone](ui-shots/03-runs/m-reviews.png) |
| New review | [Desktop](ui-shots/03-runs/d-newreview.png) | [Phone](ui-shots/03-runs/m-newreview.png) |
| Issues | [Desktop](ui-shots/03-runs/d-issues.png) | [Phone](ui-shots/03-runs/m-issues.png) |
| Reviews retry | [Desktop](ui-shots/03-runs/d-reviewerror.png) | [Phone](ui-shots/03-runs/m-reviewerror.png) |
| Review report | [Desktop](ui-shots/03-runs/d-review.png) | [Phone](ui-shots/03-runs/m-review.png) |
| Saved worker attempts | [Desktop](ui-shots/03-runs/d-attempts.png) | [Phone](ui-shots/03-runs/m-attempts.png) |
| Computer settings | [Desktop](ui-shots/05-settings/d-computer-settings.png) | [Phone](ui-shots/05-settings/m-computer-settings.png) |
| Long conversations | [Desktop](ui-shots/03-runs/d-history.png) | [Phone](ui-shots/03-runs/m-history.png) |
| History retry | [Desktop](ui-shots/03-runs/d-history-retry.png) | [Phone](ui-shots/03-runs/m-history-retry.png) |
| Bot chat | [Desktop](ui-shots/04-bots/d-chat.png) | [Phone](ui-shots/04-bots/m-chat.png) |
| Bot tools | [Desktop](ui-shots/04-bots/d-bot-tools.png) | [Phone](ui-shots/04-bots/m-bot-tools.png) |
| Inbox | [Desktop](ui-shots/04-bots/d-inbox.png) | [Phone](ui-shots/04-bots/m-inbox.png) |
| Models | [Desktop](ui-shots/05-settings/d-models.png) | [Phone](ui-shots/05-settings/m-models.png) |
| Draft review | [Desktop](ui-shots/04-bots/d-draft.png) | [Phone](ui-shots/04-bots/m-draft.png) |
| Agents | [Desktop](ui-shots/05-settings/d-agents.png) | [Phone](ui-shots/05-settings/m-agents.png) |
| Permissions | [Desktop](ui-shots/05-settings/d-permissions.png) | [Phone](ui-shots/05-settings/m-permissions.png) |
| Computer access | [Desktop](ui-shots/05-settings/d-computer.png) | [Phone](ui-shots/05-settings/m-computer.png) |
| Custom MCP | [Desktop](ui-shots/05-settings/d-custom.png) | [Phone](ui-shots/05-settings/m-custom.png) |
| Connector catalog | [Desktop](ui-shots/05-settings/d-catalog.png) | [Phone](ui-shots/05-settings/m-catalog.png) |
| Custom connector | [Desktop](ui-shots/05-settings/d-connector-setup.png) | [Phone](ui-shots/05-settings/m-connector-setup.png) |
| Tool permissions and bot access | [Desktop](ui-shots/05-settings/d-grants.png) | [Phone](ui-shots/05-settings/m-grants.png) |
| Devices | [Desktop](ui-shots/05-settings/d-devices.png) | [Phone](ui-shots/05-settings/m-devices.png) |
| Pairing sign-in | [Desktop](ui-shots/05-settings/d-pairing.png) | [Phone](ui-shots/05-settings/m-pairing.png) |
| Saved routines | [Desktop](ui-shots/06-routines/d-list.png) | [Phone](ui-shots/06-routines/m-list.png) |
| Feed watch | [Desktop](ui-shots/06-routines/d-watch.png) | [Phone](ui-shots/06-routines/m-watch.png) |
| Workflows | [Desktop](ui-shots/06-routines/d-workflows.png) | [Phone](ui-shots/06-routines/m-workflows.png) |
| Saved macros | [Desktop](ui-shots/06-routines/d-macros.png) | [Phone](ui-shots/06-routines/m-macros.png) |
| Knowledge | [Desktop](ui-shots/07-knowledge/d-knowledge.png) | [Phone](ui-shots/07-knowledge/m-knowledge.png) |
| Files | [Desktop](ui-shots/07-knowledge/d-files.png) | [Phone](ui-shots/07-knowledge/m-files.png) |
| Provider profiles | [Desktop](ui-shots/07-knowledge/d-profiles.png) | [Phone](ui-shots/07-knowledge/m-profiles.png) |
| Orb | [Desktop](ui-shots/08-voice/d-orb.png) | [Phone](ui-shots/08-voice/m-orb.png) |
| Public site | [Desktop](ui-shots/09-site/d-site.png) | [Phone](ui-shots/09-site/m-site.png) |

[Phone navigation](ui-shots/02-start/m-drawer.png) · [Phone tools](ui-shots/02-start/m-tools.png) · [Issue register](ui-audit.md) · [Decisions](overhaul-decisions.md)

## Local verification through full overhaul milestone

Workspace Clippy passed with warnings denied (`cargo clippy --workspace --offline --all-targets -- -D warnings`). All **1,036** Rust workspace tests passed with `TM_REQUIRE_PY_TESTS=1` (0 failed, 0 ignored). Tauri passed an all-targets Cargo check (`desktop/src-tauri`). The web production build, TypeScript check and `oxlint` lint passed (0 warnings, 0 errors across 182 files). The Expo mobile app passed `tsc --noEmit` and **22** logic tests. The public site passed **8** unit tests and **4** Playwright browser checks. All **163** enabled Playwright browser tests passed in the final full-suite run (6 opt-in release screenshot tasks skipped).

Routines and watches (§4.12) now cover RSS, Atom, JSON Feed, ordinary HTML pages (`kind: "url"`), and read-only MCP connector sources with automatic URL fallback, independent `digest_times` scheduling outside scan cron, quiet-hours deferral, delivery rollback on failure, cross-kind execution history, stripped cloud relay snapshots, and native mobile watch/routine controls. Knowledge, Files, Provider profiles, Orb, and Project tools are unified in pure monochrome without boxed status pills or icon tiles, with `voice_wake_word` wired across Orb, Home/Run composers, bot chat, and mobile. Mobile relay lists and approvals scope to `activeProject`, exclude archived/snoozed runs from Inbox, deduplicate notifications across refreshes, guard callbacks against host switches, and bound preview startup polling. `web/e2e/taste-guard.spec.ts` verifies F20 across all 14 primary routes at 1440px, 390px, and 320px.

Hosted GitHub Actions CI, signed installers, live third-party OAuth/provider accounts, live cloud relay migrations, sustained multi-hour live watch soaks, and physical Android/iOS hardware remain unverified. Review the [issue register](ui-audit.md) for full details.

## Local commits

### `81ac890` Record the supplied product audit and overhaul decisions

Established the audit baseline and the eight delivery milestones after the walkthrough.

```text
docs/overhaul-decisions.md | +39 -0
docs/ui-audit.md           | +497 -0
```

### `2cca0d3` Carry legacy SSE connectors from setup through tool invocation

Connected legacy SSE discovery and execution, including the SSE-only case.

```text
crates/tm-daemon/src/api/ops.rs  | +1 -1
crates/tm-daemon/src/engine.rs   | +1 -1
crates/tm-daemon/src/mcp_http.rs | +19 -3
crates/tm-daemon/src/mcp_user.rs | +10 -0
web/e2e/first-use.spec.ts        | +16 -0
web/src/api.ts                   | +6 -4
web/src/settings/OpsPanels.tsx   | +5 -4
```

### `cde72ef` Recover device setup and handle empty project settings

Made sign-in recoverable and fixed Connection on a fresh project.

```text
crates/tm-daemon/src/project_config.rs | +8 -2
web/e2e/first-use.spec.ts              | +28 -0
web/src/pages/Connect.tsx              | +3 -3
web/src/pages/Settings.tsx             | +13 -9
web/src/pages/SignIn.tsx               | +42 -60
web/src/styles.css                     | +37 -0
```

### `a9ac671` Lint the web app and browser tests in CI with warnings denied

Added the web lint gate and removed obsolete code that prevented a clean run.

```text
.github/workflows/ci.yml                  | +1 -0
web/e2e/ade-runs.spec.ts                  | +1 -1
web/e2e/fixtures.ts                       | +2 -0
web/package-lock.json                     | +389 -103
web/package.json                          | +2 -0
web/src/App.tsx                           | +1 -1
web/src/api.ts                            | +1 -1
web/src/components/AssistantWorkspace.tsx | +1 -1
web/src/pages/Settings.tsx                | +1 -1
web/src/remote.ts                         | +1 -1
web/src/rolechoice.ts                     | +1 -1
web/src/run/McpAppFrame.tsx               | +1 -1
```

### `0a3a60e` Record setup fixes and device-width verification

Recorded the setup fixes with real desktop and phone captures.

```text
docs/ui-audit.md                                 | +15 -3
docs/ui-shots/01-setup/d-connect.png             | binary · 199,039 bytes
docs/ui-shots/01-setup/d-settings-connection.png | binary · 176,752 bytes
docs/ui-shots/01-setup/d-settings-tools.png      | binary · 192,113 bytes
docs/ui-shots/01-setup/d-signin.png              | binary · 33,108 bytes
docs/ui-shots/01-setup/m-connect.png             | binary · 72,148 bytes
docs/ui-shots/01-setup/m-settings-connection.png | binary · 50,818 bytes
docs/ui-shots/01-setup/m-settings-tools.png      | binary · 45,666 bytes
docs/ui-shots/01-setup/m-signin.png              | binary · 26,111 bytes
```

### `77b09e6` Give the workspace one navigation rail and a phone-sized tools menu

Replaced automatic page tabs with search and explicit split view and moved phone utilities into a menu.

```text
web/e2e/fixes.spec.ts                | +8 -24
web/e2e/parity.spec.ts               | +1 -1
web/e2e/phase1.spec.ts               | +3 -1
web/e2e/phase3.spec.ts               | +3 -1
web/e2e/shell.spec.ts                | +34 -14
web/index.html                       | +1 -1
web/src/App.tsx                      | +76 -313
web/src/commands.ts                  | +4 -4
web/src/components/ServerControl.tsx | +7 -7
web/src/main.tsx                     | +0 -49
web/src/pages/RunView.tsx            | +1 -11
web/src/pages/Settings.tsx           | +4 -4
web/src/shell/SplitWorkspace.tsx     | +12 -13
web/src/shell/TitleBar.tsx           | +80 -38
web/src/shell/useNarrow.ts           | +12 -0
web/src/styles.css                   | +166 -130
```

### `22c6163` Scope Git review patches and file lists to project files

Excluded runtime files from review and preserved literal source paths.

```text
crates/tm-core/src/types.rs | +17 -3
crates/tm-review/src/git.rs | +52 -11
```

### `d8c3040` Enforce unique bot names and keep existing bots linked by ID

Rejected naming conflicts and kept existing bot references valid.

```text
crates/tm-daemon/src/bots.rs | +153 -26
```

### `6deefdf` Model mobile budget pauses, provider recovery and actionable run decisions

Added phone logic and regression coverage for paused and waiting runs.

```text
mobile/scripts/mobile-logic.test.mjs    | +84 -0
mobile/src/runState.ts                  | +46 -0
mobile/src/screens/PageReaderScreen.tsx | +2 -1
mobile/src/store/machineLogic.ts        | +2 -2
mobile/src/transport/client.ts          | +42 -17
mobile/src/types.ts                     | +15 -0
mobile/src/voice/localSpeech.ts         | +1 -1
```

### `99153b1` Give the phone one navigation menu, Home, Inbox and a monochrome reading layout

Put new work on Home and pending decisions in Inbox with a single navigation menu.

```text
mobile/App.tsx                               | +221 -375
mobile/app.json                              | +1 -1
mobile/package.json                          | +3 -0
mobile/scripts/mobile-logic.test.mjs         | +21 -0
mobile/src/components/Approval.tsx           | +51 -0
mobile/src/components/BotCardMobile.tsx      | +1 -1
mobile/src/components/DiffCardView.tsx       | +5 -5
mobile/src/components/PreviewDesignBridge.ts | +1 -1
mobile/src/components/UI.tsx                 | +123 -0
mobile/src/components/VoiceButton.tsx        | +79 -0
mobile/src/native/notifications.ts           | +3 -2
mobile/src/screens/BotsScreen.tsx            | +1 -1
mobile/src/screens/FilesScreen.tsx           | +1 -1
mobile/src/screens/IssuesScreen.tsx          | +1 -1
mobile/src/screens/MachinesScreen.tsx        | +7 -7
mobile/src/screens/PairScreen.tsx            | +2 -2
mobile/src/screens/PreviewScreen.tsx         | +5 -5
mobile/src/screens/RunDetailScreen.tsx       | +10 -10
mobile/src/screens/RunsScreen.tsx            | +134 -331
mobile/src/theme.ts                          | +31 -62
mobile/src/useResource.ts                    | +40 -0
mobile/types/offline-stubs.d.ts              | +37 -5
```

### `9dea595` Keep runtime metadata out of run counts, patches and review reports

Corrected CLI and daemon change totals, including older reports.

```text
crates/tm-daemon/src/api.rs         | +1 -1
crates/tm-daemon/src/api/desk.rs    | +25 -44
crates/tm-daemon/src/api/studio.rs  | +1 -1
crates/tm-daemon/src/cli.rs         | +10 -17
crates/tm-daemon/src/dev_tools.rs   | +1 -2
crates/tm-daemon/src/engine.rs      | +16 -29
crates/tm-daemon/src/git.rs         | +16 -13
crates/tm-daemon/src/handoff.rs     | +10 -14
crates/tm-daemon/src/race.rs        | +1 -6
crates/tm-daemon/src/report.rs      | +4 -3
crates/tm-daemon/src/review_tour.rs | +16 -7
crates/tm-daemon/src/store.rs       | +22 -0
crates/tm-daemon/src/swarm.rs       | +2 -4
crates/tm-daemon/src/tests.rs       | +86 -0
```

### `399fc15` Check daemon health before treating an isolated request failure as an outage

Coalesced health probes to avoid a retry loop on an isolated endpoint failure.

```text
web/src/api.ts | +18 -2
```

### `2ced259` Load native font assets and align phone types with Expo

Made Expo asset loading and native type checking work in the real project.

```text
mobile/.gitignore                    | +3 -0
mobile/package.json                  | +1 -0
mobile/src/components/UI.tsx         | +1 -1
mobile/src/native/notifications.ts   | +2 -1
mobile/src/screens/PreviewScreen.tsx | +1 -1
mobile/types/offline-stubs.d.ts      | +6 -3
```

### `c9e0fb0` Show bot activity and recover failed setup, editing and directory requests

Added a single directory with activity, retry and a grant-preserving editor.

```text
web/e2e/bot-directory.spec.ts         | +183 -0
web/e2e/ops.spec.ts                   | +19 -78
web/src/components/BotEditorModal.tsx | +265 -406
web/src/pages/Bots.css                | +266 -0
web/src/pages/Bots.tsx                | +225 -277
```

### `c003a3f` Stream phone activity and review the full plan before recovering a run

Connected native live events, plan inspection and recovery to run detail.

```text
mobile/App.tsx                         | +3 -2
mobile/scripts/mobile-logic.test.mjs   | +39 -0
mobile/src/screens/RunDetailScreen.tsx | +252 -404
mobile/src/transport/client.ts         | +57 -22
mobile/src/types.ts                    | +5 -1
mobile/types/offline-stubs.d.ts        | +4 -0
```

### `24c19ba` Skip unconfigured model catalogs and register concurrent provider checks before unlock

Avoided unnecessary provider probes and closed a race between simultaneous requests.

```text
crates/tm-daemon/src/provider_cache.rs | +24 -3
crates/tm-harness/src/providers.rs     | +8 -4
```

### `1df97e0` Validate first runs before creating a folder or switching projects

Kept invalid first requests from switching or creating the project.

```text
crates/tm-daemon/src/api.rs   | +53 -45
crates/tm-daemon/src/tests.rs | +6 -0
```

### `33e84db` Stage attachments before launching a run or race and carry goals to every entrant

Made attachments available from the first turn and kept the same goal across a race.

```text
crates/tm-daemon/src/api.rs      | +41 -16
crates/tm-daemon/src/api/race.rs | +18 -3
crates/tm-daemon/src/tests.rs    | +12 -1
web/src/api.ts                   | +4 -0
```

### `a437b27` Exercise split and unified review against a real source change

Made diff assertions depend on actual project code.

```text
web/e2e/fixtures.ts    | +4 -2
web/e2e/phase1.spec.ts | +12 -3
```

### `1001997` Recover empty model setup and seed roles after rechecking providers

Made the first model connection usable without refreshing the page.

```text
web/src/components/ProviderSetup.tsx | +21 -19
```

### `00f39c9` Share one centred start form and keep project choices and drafts in reach

Merged the two start screens and made options usable at 320 × 520.

```text
web/e2e/ade-runs.spec.ts              | +2 -1
web/e2e/fixes.spec.ts                 | +20 -23
web/e2e/production.spec.ts            | +8 -1
web/e2e/race.spec.ts                  | +2 -0
web/e2e/run-options.spec.ts           | +5 -0
web/e2e/start.spec.ts                 | +128 -0
web/src/App.tsx                       | +25 -10
web/src/components/RunKanbanBoard.tsx | +0 -164
web/src/composer.tsx                  | +4 -0
web/src/openProject.ts                | +9 -2
web/src/pages/Gallery.css             | +314 -0
web/src/pages/Gallery.tsx             | +515 -895
web/src/pages/NewRun.tsx              | +0 -637
web/src/prefs.ts                      | +0 -4
web/src/runs.ts                       | +1 -6
web/src/styles.css                    | +34 -1
```

### `a5dc2f1` Isolate review fixtures and require the inline editor to open

Prevented earlier test merges from making a later editor test vacuous.

```text
web/e2e/fixes.spec.ts  | +2 -6
web/e2e/fixtures.ts    | +10 -0
web/e2e/phase1.spec.ts | +2 -8
web/e2e/phase3.spec.ts | +6 -9
```

### `306e262` Document the start flow and capture desktop and phone regression evidence

Updated the issue register and saved paired screenshots of setup, bot and run states.

```text
docs/overhaul-decisions.md                | +7 -0
docs/ui-audit.md                          | +32 -8
docs/ui-shots/02-start/d-clone.png        | binary · 60,471 bytes
docs/ui-shots/02-start/d-home-Options.png | binary · 104,750 bytes
docs/ui-shots/02-start/d-home-light.png   | binary · 98,645 bytes
docs/ui-shots/02-start/d-home.png         | binary · 97,172 bytes
docs/ui-shots/02-start/d-missing.png      | binary · 58,045 bytes
docs/ui-shots/02-start/d-new.png          | binary · 72,688 bytes
docs/ui-shots/02-start/m-clone.png        | binary · 23,134 bytes
docs/ui-shots/02-start/m-drawer.png       | binary · 43,458 bytes
docs/ui-shots/02-start/m-home-Options.png | binary · 42,577 bytes
docs/ui-shots/02-start/m-home-light.png   | binary · 53,781 bytes
docs/ui-shots/02-start/m-home.png         | binary · 51,745 bytes
docs/ui-shots/02-start/m-missing.png      | binary · 19,960 bytes
docs/ui-shots/02-start/m-new.png          | binary · 30,116 bytes
docs/ui-shots/02-start/m-tools.png        | binary · 51,301 bytes
docs/ui-shots/03-runs/d-race.png          | binary · 73,599 bytes
docs/ui-shots/03-runs/d-shared.png        | binary · 42,824 bytes
docs/ui-shots/03-runs/m-race.png          | binary · 32,031 bytes
docs/ui-shots/03-runs/m-shared.png        | binary · 35,979 bytes
docs/ui-shots/04-bots/d-boterror.png      | binary · 43,537 bytes
docs/ui-shots/04-bots/d-bots-light.png    | binary · 50,362 bytes
docs/ui-shots/04-bots/d-bots.png          | binary · 48,755 bytes
docs/ui-shots/04-bots/d-editor.png        | binary · 57,666 bytes
docs/ui-shots/04-bots/m-boterror.png      | binary · 24,660 bytes
docs/ui-shots/04-bots/m-bots-light.png    | binary · 27,341 bytes
docs/ui-shots/04-bots/m-bots.png          | binary · 26,792 bytes
docs/ui-shots/04-bots/m-editor.png        | binary · 31,481 bytes
```

### `f6db2d5` Record local milestone statistics, verification and screenshot pairs

Indexed local verification, captures and per-file changes through the start milestone.

```text
docs/overhaul-progress.md | +370 -0
```

### `138b7e8` Isolate scripted browser providers from unrelated installed CLIs

Restricted the scripted provider fixture to its own tools for reproducible runs.

```text
web/e2e/setup.ts | +4 -1
```

### `8acb866` Open run tools on demand and fit all five views at phone width

Gave the main thread the full pane and made all five views accessible at 320px.

```text
web/e2e/run-navigation.spec.ts | +30 -0
web/src/overlay.tsx            | +16 -21
web/src/pages/RunView.css      | +66 -0
web/src/pages/RunView.tsx      | +45 -144
web/src/prefs.ts               | +0 -3
```

### `f02d58b` Show recorded agents on every run and recover worker updates independently

Linked participants to their activity and isolated worker board errors.

```text
web/e2e/run-navigation.spec.ts | +32 -1
web/src/pages/RunView.css      | +38 -0
web/src/pages/RunView.tsx      | +25 -40
web/src/query.ts               | +2 -2
web/src/run/Flow.tsx           | +12 -12
web/src/run/SwarmLens.tsx      | +326 -270
```

### `fa0b10a` Report recorded check results independently of merges, requests and warnings

Separated observed check verdicts from tool calls and merge status across clients.

```text
crates/tm-daemon/src/report.rs         | +108 -64
mobile/src/screens/RunDetailScreen.tsx | +11 -0
mobile/src/types.ts                    | +3 -0
web/e2e/run-navigation.spec.ts         | +22 -0
web/src/api.ts                         | +1 -1
web/src/pages/RunView.css              | +6 -0
web/src/pages/RunView.tsx              | +16 -44
web/src/run/MissionLens.tsx            | +1 -1
web/src/run/ReviewLens.tsx             | +11 -14
```

### `602670c` Fit plan dependencies to each pane and balance usage metrics

Used a readable ordered plan for narrow panes and balanced the metrics grid.

```text
web/e2e/run-navigation.spec.ts | +19 -0
web/src/pages/RunView.css      | +47 -0
web/src/run/MissionLens.tsx    | +42 -20
```

### `97c7000` Consolidate checkpoints in Activity with retry, fork settings and confirmed restore

Kept checkpoint history and confirmed restore in one place.

```text
web/e2e/ade-runs.spec.ts       | +7 -4
web/e2e/fixes.spec.ts          | +1 -1
web/e2e/run-navigation.spec.ts | +18 -0
web/src/api.ts                 | +1 -5
web/src/pages/RunView.css      | +7 -0
web/src/pages/RunView.tsx      | +2 -31
web/src/run/RunMilestones.tsx  | +93 -196
web/src/run/TelemetryLens.tsx  | +2 -123
```

### `ec1bab7` Prioritize changed files, recover failed reviews and protect unsaved edits

Moved secondary actions behind Review tools and protected unsaved file changes.

```text
web/e2e/appearance.ts          | +24 -0
web/e2e/fixes.spec.ts          | +1 -0
web/e2e/parity.spec.ts         | +2 -2
web/e2e/phase3.spec.ts         | +1 -0
web/e2e/production.spec.ts     | +1 -1
web/e2e/run-navigation.spec.ts | +32 -1
web/e2e/start.spec.ts          | +2 -23
web/src/pages/RunView.css      | +85 -0
web/src/pages/RunView.tsx      | +3 -6
web/src/run/ReviewLens.tsx     | +218 -231
```

### `70bde5f` Require Python integration tools in CI and explain missing local dependencies

Made missing Python integration dependencies fail the strict CI run.

```text
.github/workflows/ci.yml          | +1 -0
crates/tm-daemon/src/doc_tools.rs | +16 -0
crates/tm-daemon/src/gates.rs     | +3 -0
crates/tm-daemon/src/tests.rs     | +17 -0
```

### `89ea772` Keep the streamed plan payload out of finished run summaries

Kept serialized plan chunks in the transcript while showing prose in the result.

```text
crates/tm-daemon/src/report.rs | +32 -1
web/e2e/production.spec.ts     | +1 -0
```

### `56b3b12` Preserve occupied worktrees when preparing and retiring run checkouts

Preserved uncommitted files in locked and occupied worker directories during retries.

```text
crates/tm-daemon/src/api/desk.rs | +0 -4
crates/tm-daemon/src/engine.rs   | +16 -24
crates/tm-daemon/src/preview.rs  | +1 -4
```

### `a2cf867` Record run-view fixes and paired desktop and phone captures

Paired eight desktop and phone captures with the run issue register.

```text
docs/overhaul-decisions.md               | +5 -1
docs/ui-audit.md                         | +8 -2
docs/ui-shots/03-runs/d-checkpoints.png  | binary · 134,119 bytes
docs/ui-shots/03-runs/d-review-tools.png | binary · 154,295 bytes
docs/ui-shots/03-runs/d-run-Agents.png   | binary · 110,801 bytes
docs/ui-shots/03-runs/d-run-Plan.png     | binary · 123,027 bytes
docs/ui-shots/03-runs/d-run-Review.png   | binary · 155,539 bytes
docs/ui-shots/03-runs/d-run-Usage.png    | binary · 144,324 bytes
docs/ui-shots/03-runs/d-run.png          | binary · 129,878 bytes
docs/ui-shots/03-runs/d-summary.png      | binary · 141,627 bytes
docs/ui-shots/03-runs/m-checkpoints.png  | binary · 51,886 bytes
docs/ui-shots/03-runs/m-review-tools.png | binary · 57,103 bytes
docs/ui-shots/03-runs/m-run-Agents.png   | binary · 50,122 bytes
docs/ui-shots/03-runs/m-run-Plan.png     | binary · 54,563 bytes
docs/ui-shots/03-runs/m-run-Review.png   | binary · 58,524 bytes
docs/ui-shots/03-runs/m-run-Usage.png    | binary · 66,743 bytes
docs/ui-shots/03-runs/m-run.png          | binary · 62,115 bytes
docs/ui-shots/03-runs/m-summary.png      | binary · 70,579 bytes
```

### `4bfea17` Keep race comparisons readable on phones and recover interrupted results

Stacked comparisons when narrow and blocked merges from stale results.

```text
web/e2e/race.spec.ts   | +30 -4
web/src/api.ts         | +8 -7
web/src/pages/Race.css | +38 -0
web/src/pages/Race.tsx | +92 -85
web/src/styles.css     | +6 -0
```

### `6175e6d` Make shared runs legible and preserve feedback through delivery failures

Handled expired links, read-only shares, long snapshots and interrupted drafts.

```text
web/e2e/parity.spec.ts      | +2 -2
web/e2e/shared-run.spec.ts  | +58 -0
web/src/api.ts              | +1 -1
web/src/format.ts           | +2 -2
web/src/pages/SharedRun.css | +58 -0
web/src/pages/SharedRun.tsx | +118 -153
```

### `9653fda` Recover subagent activity and coalesce bot session reads during streaming

Tested sibling navigation and limited a 201-event burst to two successful reads including initial load.

```text
web/e2e/ade-runs.spec.ts       | +57 -1
web/src/App.tsx                | +3 -3
web/src/api.ts                 | +1 -1
web/src/pages/SubagentView.css | +35 -0
web/src/pages/SubagentView.tsx | +125 -99
web/src/run/Flow.tsx           | +2 -2
```

### `ccc955b` Keep review drafts, distinguish cancelled checks and recover issue browsing

Kept review drafts across tab changes, recovered tracker failures and distinguished cancellation.

```text
crates/tm-daemon/src/api.rs   | +1 -0
crates/tm-daemon/src/tests.rs | +6 -1
web/e2e/reviews.spec.ts       | +97 -0
web/src/App.tsx               | +1 -1
web/src/api.ts                | +6 -5
web/src/pages/Reviews.css     | +64 -0
web/src/pages/Reviews.tsx     | +210 -285
```

### `3c08b37` Document comparison, sharing, subagent and review behavior at both widths

Captured reviews, issues, subagents, race and sharing and updated the audit.

```text
docs/ui-audit.md                        | +5 -2
docs/ui-shots/03-runs/d-botagent.png    | binary · 58,306 bytes
docs/ui-shots/03-runs/d-issues.png      | binary · 72,973 bytes
docs/ui-shots/03-runs/d-newreview.png   | binary · 96,288 bytes
docs/ui-shots/03-runs/d-race.png        | binary · 72,691 bytes
docs/ui-shots/03-runs/d-review.png      | binary · 68,621 bytes
docs/ui-shots/03-runs/d-reviewerror.png | binary · 66,531 bytes
docs/ui-shots/03-runs/d-reviews.png     | binary · 68,589 bytes
docs/ui-shots/03-runs/d-shared.png      | binary · 52,638 bytes
docs/ui-shots/03-runs/d-subagent.png    | binary · 85,372 bytes
docs/ui-shots/03-runs/m-botagent.png    | binary · 31,756 bytes
docs/ui-shots/03-runs/m-issues.png      | binary · 33,609 bytes
docs/ui-shots/03-runs/m-newreview.png   | binary · 55,470 bytes
docs/ui-shots/03-runs/m-race.png        | binary · 36,680 bytes
docs/ui-shots/03-runs/m-review.png      | binary · 25,943 bytes
docs/ui-shots/03-runs/m-reviewerror.png | binary · 27,795 bytes
docs/ui-shots/03-runs/m-reviews.png     | binary · 28,158 bytes
docs/ui-shots/03-runs/m-shared.png      | binary · 44,013 bytes
docs/ui-shots/03-runs/m-subagent.png    | binary · 34,179 bytes
```

### `18aa8ad` Open current changes in Review and reserve the side panel for saved attempts

Routed current changes to Review and limited the side panel to saved patches and their notes.

```text
web/e2e/run-navigation.spec.ts | +27 -0
web/e2e/runview.spec.ts        | +6 -4
web/src/commands.ts            | +1 -1
web/src/pages/RunView.css      | +10 -0
web/src/pages/RunView.tsx      | +13 -13
web/src/pages/Settings.tsx     | +1 -1
web/src/prefs.ts               | +1 -1
web/src/run/Diff.tsx           | +56 -123
web/src/run/ReviewLens.tsx     | +10 -6
```

### `ce31e00` Record the review and attempt split with regression evidence

Recorded the navigation change, recovery evidence and paired Attempts images.

```text
docs/overhaul-decisions.md           | +2 -2
docs/ui-audit.md                     | +2 -1
docs/ui-shots/03-runs/d-attempts.png | binary · 140,126 bytes
docs/ui-shots/03-runs/m-attempts.png | binary · 29,715 bytes
```

### `ad2d82b` Load Computer settings before editing and isolate voice status failures

Prevented a delayed voice status response from replacing edits and kept saved model choices during discovery.

```text
web/e2e/ops.spec.ts                          | +2 -2
web/e2e/settings.spec.ts                     | +28 -0
web/src/api.ts                               | +3 -3
web/src/components/ComputerSettingsPanel.tsx | +36 -72
```

### `6f8a982` Keep phone Settings navigation clear of Computer controls after scrolling

Made stacked navigation scroll away and tested that phone controls remain tappable.

```text
web/e2e/settings.spec.ts | +16 -0
web/src/styles.css       | +32 -0
```

### `de4c525` Record Computer settings recovery and scrolled phone layout

Added paired Computer settings captures after checking the form below the navigation.

```text
docs/ui-audit.md                                  | +5 -0
docs/ui-shots/05-settings/d-computer-settings.png | binary · 149,882 bytes
docs/ui-shots/05-settings/m-computer-settings.png | binary · 55,637 bytes
```

### `ea45ba6` Report run and settings verification with paired screenshots and commit statistics

Recorded the previous run and settings milestone with 68 screenshot links.

```text
docs/overhaul-progress.md | +309 -3
```

### `94bcba3` Bound initial run history and recover interrupted searches without retry loops

Render 20 recent turns, open distant matches directly and retry interrupted reads at the same cursor.

```text
web/e2e/run-history.spec.ts    | +80 -0
web/src/api.ts                 | +1 -1
web/src/pages/RunView.css      | +24 -0
web/src/pages/RunView.tsx      | +49 -31
web/src/pages/SubagentView.tsx | +8 -17
web/src/run/model.ts           | +51 -24
```

### `3344e77` Record conversation history and retry behavior at both widths

Documented the long conversation and recovery checks with paired captures.

```text
docs/ui-audit.md                          | +2 -1
docs/ui-shots/03-runs/d-history-retry.png | binary · 115,004 bytes
docs/ui-shots/03-runs/d-history.png       | binary · 115,915 bytes
docs/ui-shots/03-runs/m-history-retry.png | binary · 62,758 bytes
docs/ui-shots/03-runs/m-history.png       | binary · 60,623 bytes
```

### `901e97e` Report conversation checks and paired history captures

Recorded the history verification and paired screenshots.

```text
docs/overhaul-progress.md | +37 -2
```

### `6d8a53e` Resolve Computer shortcuts and older session links in one bot workspace

Retired the standalone Computer page and opened older session links in the owning bot’s chat.

```text
web/e2e/bot-directory.spec.ts             | +19 -0
web/e2e/bots-background.spec.ts           | +1 -1
web/e2e/ops.spec.ts                       | +2 -2
web/e2e/run-options.spec.ts               | +1 -1
web/e2e/shell.spec.ts                     | +2 -1
web/src/App.tsx                           | +4 -11
web/src/components/AssistantWorkspace.tsx | +68 -72
web/src/pages/Bots.tsx                    | +1 -1
web/src/pages/Computer.tsx                | +0 -12
web/src/pages/Connect.tsx                 | +2 -2
web/src/router.tsx                        | +14 -3
```

### `467234a` Give bot chat one Tools panel and keep drafts intact on narrow screens

Replaced duplicate chat controls with one panel, protected unsent messages and removed obsolete artwork and styles.

```text
web/e2e/bot-directory.spec.ts             | +26 -0
web/e2e/ops.spec.ts                       | +16 -11
web/e2e/run-options.spec.ts               | +2 -1
web/src/components/AssistantWorkspace.tsx | +84 -276
web/src/pages/Bots.css                    | +62 -0
web/src/styles.css                        | +0 -159
```

### `0b3b652` Record bot routing and chat tools at desktop and phone widths

Updated F14 and F15 with desktop and phone evidence for bot chat and tools.

```text
docs/ui-audit.md                      | +9 -6
docs/ui-shots/04-bots/d-bot-tools.png | binary · 75,410 bytes
docs/ui-shots/04-bots/d-chat.png      | binary · 70,073 bytes
docs/ui-shots/04-bots/m-bot-tools.png | binary · 13,625 bytes
docs/ui-shots/04-bots/m-chat.png      | binary · 45,301 bytes
```

### `63c3e12` Report bot workspace changes and full browser verification

Reported bot workspace checks and the paired screenshots.

```text
docs/overhaul-progress.md | +55 -2
```

### `6a8f071` Page pending bot requests across assistants and prioritize them in relay snapshots

Read requests for all bots in one page and keep unanswered items ahead of completed activity in the relay.

```text
crates/tm-daemon/src/api.rs       | +1 -0
crates/tm-daemon/src/api/ops.rs   | +18 -0
crates/tm-daemon/src/bot_cards.rs | +45 -3
crates/tm-daemon/src/supabase.rs  | +3 -1
```

### `9a88a86` Read the complete JSON-RPC body in the legacy SSE fixture

Read split HTTP requests completely and skip SSE replies for JSON-RPC notifications.

```text
crates/tm-daemon/src/mcp_http.rs | +38 -8
```

### `cba717a` Keep pending requests and bind draft delivery to the exact reviewed arguments

Keep unanswered cards during cleanup, show complete draft fields, preserve edits after failure and reject stale sends.

```text
crates/tm-daemon/src/bot_cards.rs         | +40 -16
mobile/scripts/mobile-logic.test.mjs      | +4 -3
mobile/src/components/BotCardMobile.tsx   | +15 -11
mobile/src/screens/BotsScreen.tsx         | +5 -3
mobile/src/transport/client.ts            | +1 -0
web/src/api.ts                            | +1 -0
web/src/components/AssistantWorkspace.tsx | +7 -5
web/src/components/BotCard.tsx            | +20 -10
web/src/pages/Orb.tsx                     | +23 -10
```

### `78c8f65` Bring run decisions, bot requests and quiet watch scans into Inbox

Open pending decisions from the sidebar, inspect watch outcomes and review drafts before acting.

```text
crates/tm-daemon/src/computer_team.rs | +1 -1
web/e2e/inbox.spec.ts                 | +83 -0
web/src/App.tsx                       | +8 -1
web/src/api.ts                        | +4 -0
web/src/pages/Inbox.css               | +44 -0
web/src/pages/Inbox.tsx               | +135 -0
```

### `57423e5` Show bot decisions and recent watch scans in the phone Inbox over direct and relay connections

Surface bot requests and watch summaries alongside run decisions on mobile, including the synced relay snapshot.

```text
mobile/App.tsx                        | +2 -2
mobile/scripts/mobile-logic.test.mjs  | +18 -0
mobile/src/components/BotRequests.tsx | +85 -0
mobile/src/screens/RunsScreen.tsx     | +3 -1
mobile/src/transport/client.ts        | +22 -0
mobile/src/types.ts                   | +11 -0
```

### `84f0a58` Document Inbox, draft review and phone behavior with paired captures

Documented F12 and the reviewed payload contract with paired screenshots.

```text
docs/bots-end-goal-plan.md        | +2 -1
docs/overhaul-decisions.md        | +1 -1
docs/ui-audit.md                  | +6 -3
docs/ui-shots/04-bots/d-draft.png | binary · 51,917 bytes
docs/ui-shots/04-bots/d-inbox.png | binary · 68,574 bytes
docs/ui-shots/04-bots/m-draft.png | binary · 27,008 bytes
docs/ui-shots/04-bots/m-inbox.png | binary · 41,686 bytes
```

### `2ff2470` Keep recent runs visible with Inbox on compact desktops and wait for Search before shortcuts

Preserved recent run space at 768px height and made shortcut checks wait for the shell.

```text
web/e2e/shell.spec.ts | +2 -1
web/src/styles.css    | +5 -0
```

### `5b13679` Give Models independent checks and retries for provider status, catalogs and profiles

Bound provider and runtime requests, preserved usable results during errors and aligned provider rows.

```text
web/e2e/providers.spec.ts   | +31 -0
web/src/api.ts              | +3 -3
web/src/pages/Providers.css | +49 -0
web/src/pages/Providers.tsx | +89 -75
web/src/styles.css          | +0 -7
```

### `388f199` Record provider recovery checks and responsive Models layouts

Updated F4 and recorded the desktop and mobile web layouts after retry.

```text
docs/ui-audit.md                       | +5 -4
docs/ui-shots/05-settings/d-models.png | binary · 103,219 bytes
docs/ui-shots/05-settings/m-models.png | binary · 50,297 bytes
```


### `4da2f43` Report Inbox and Models verification with commit statistics

Recorded Inbox and Models verification and per-file changes.

```text
docs/overhaul-progress.md | +120 -3
```

### `a4c09e1` Give Settings one category menu and keep approval choices tied to saved values

Separated permissions, computer access and updates, preserved section links and restored saved approvals after failed changes.

```text
web/e2e/production.spec.ts | +3 -3
web/e2e/settings.spec.ts   | +59 -6
web/e2e/web-access.spec.ts | +1 -1
web/src/api.ts             | +1 -1
web/src/pages/Settings.css | +85 -0
web/src/pages/Settings.tsx | +508 -524
web/src/styles.css         | +2 -124
```

### `ef6c3d5` Record Settings navigation, approval recovery and responsive layouts

Marked F16 fixed and added desktop and phone captures of three categories.

```text
docs/ui-audit.md                            | +7 -5
docs/ui-shots/05-settings/d-agents.png      | binary · 131,215 bytes
docs/ui-shots/05-settings/d-computer.png    | binary · 130,140 bytes
docs/ui-shots/05-settings/d-permissions.png | binary · 150,465 bytes
docs/ui-shots/05-settings/m-agents.png      | binary · 52,273 bytes
docs/ui-shots/05-settings/m-computer.png    | binary · 59,399 bytes
docs/ui-shots/05-settings/m-permissions.png | binary · 61,382 bytes
```

### `722fbd0` Validate custom MCP setup and vault every manual header value

Labeled custom MCP inputs, isolated credentials by transport and verified that arbitrary header values stay out of project files and server lists.

```text
web/e2e/first-use.spec.ts            | +65 -1
web/src/pages/Settings.tsx           | +2 -1
web/src/settings/CustomConnector.css | +19 -0
web/src/settings/CustomConnector.tsx | +113 -0
web/src/settings/OpsPanels.tsx       | +11 -143
```

### `2799153` Document custom connector coverage and remaining health checks

Recorded the custom setup walkthrough and the remaining connector health work.

```text
docs/ui-audit.md                       | +2 -0
docs/ui-shots/05-settings/d-custom.png | binary · 130,836 bytes
docs/ui-shots/05-settings/m-custom.png | binary · 48,495 bytes
```

### `712499a` Report Settings and custom MCP verification with per-file statistics

Recorded Settings and custom server setup verification with per-file statistics.

```text
docs/overhaul-progress.md | +67 -2
```

### `77af852` Report observed connector health to desktop and paired phones

Showed observed connector health for granted services in the desktop client and paired phone directory.

```text
crates/tm-daemon/src/api/ops.rs      | +21 -14
crates/tm-daemon/src/mcp_http.rs     | +20 -11
crates/tm-daemon/src/mcp_user.rs     | +89 -7
crates/tm-daemon/src/supabase.rs     | +1 -10
mobile/scripts/mobile-logic.test.mjs | +17 -0
mobile/src/screens/BotsScreen.tsx    | +30 -5
mobile/src/transport/client.ts       | +14 -5
mobile/src/types.ts                  | +7 -0
```

### `644c16e` Mediate bot and specialist connector calls through live grants and reviewed drafts

Routed bot and specialist calls through active grants and reviewed drafts, scoped tool permissions to the project and connector, and checked access again at execution.

```text
crates/tm-daemon/src/api/ops.rs       | +43 -46
crates/tm-daemon/src/computer_team.rs | +184 -162
crates/tm-daemon/src/mcp_user.rs      | +39 -0
```

### `a491ab1` perf, style : overhaul

Moved the catalog, installed services, grants and custom setup into Connectors and kept existing Settings links working.

```text
web/e2e/connectors.spec.ts                | +100 -0
web/e2e/first-use.spec.ts                 | +7 -3
web/e2e/fixes.spec.ts                     | +4 -3
web/e2e/ops.spec.ts                       | +2 -2
web/e2e/phase4.spec.ts                    | +1 -1
web/e2e/shell.spec.ts                     | +1 -1
web/src/App.tsx                           | +10 -4
web/src/commands.ts                       | +1 -0
web/src/components/AssistantWorkspace.tsx | +1 -1
web/src/pages/Connect.tsx                 | +2 -2
web/src/pages/Connectors.css              | +67 -0
web/src/pages/Connectors.tsx              | +286 -0
web/src/pages/Inbox.tsx                   | +1 -1
web/src/pages/Settings.tsx                | +6 -3
web/src/router.tsx                        | +7 -0
web/src/settings/ConnectorRow.tsx         | +161 -0
web/src/settings/OpsPanels.tsx            | +1 -514
web/src/shell/SplitWorkspace.tsx          | +2 -1
```

### `1f8e604` Verify persisted connector grants and cleared credentials after reopening setup

Checked grant persistence and removal of hidden credentials after reopening setup.

```text
web/e2e/connectors.spec.ts | +2 -2
web/e2e/first-use.spec.ts  | +4 -0
```

### `3ba2a2c` Keep recent runs visible on short desktops and isolate the MCP browser fixture

Restored room for recent runs on short desktops and gave the MCP elicitation test its own finished run.

```text
web/e2e/fixes.spec.ts | +6 -4
web/src/styles.css    | +2 -2
```

### `a43a436` Reject stale bot connector edits before they can restore revoked access

Compared the previous grant list on save to prevent a stale editor from silently restoring access.

```text
crates/tm-daemon/src/bots.rs          | +21 -0
web/e2e/bot-directory.spec.ts         | +1 -1
web/src/api.ts                        | +1 -0
web/src/components/BotEditorModal.tsx | +4 -2
web/src/settings/ConnectorRow.tsx     | +7 -3
```

### `d10fb90` Refresh cached connector health and exercise expanded grants at three widths

Refreshed expiring local health observations once per minute while visible and checked expanded permissions at three widths.

```text
web/e2e/connectors.spec.ts   | +8 -0
web/src/pages/Connectors.tsx | +7 -5
```

### `679a840` Lead Devices with pairing and revocation and recover failed access checks

Replaced uneven device cards with ordered sections, preserved pairing input on retry and removed duplicate and broken shortcuts.

```text
web/e2e/connect.spec.ts   | +28 -0
web/src/api.ts            | +1 -1
web/src/commands.ts       | +5 -5
web/src/pages/Connect.tsx | +89 -100
web/src/pages/Devices.css | +47 -0
web/src/pages/SignIn.tsx  | +1 -1
web/src/styles.css        | +0 -9
```

### `6fb7197` Bound local MCP exchanges and isolate stalled processes by connector

Bound both sides of a local MCP exchange and reaped silent children without holding a global process lock.

```text
crates/tm-daemon/src/mcp_http.rs | +74 -37
```

### `e886829` Resolve connector tool permissions in a batch and persist changed entries once

Resolved preset identity once per probe and batched permission updates without changing the order of returned tools.

```text
crates/tm-daemon/src/api/ops.rs   | +3 -3
crates/tm-daemon/src/bot_cards.rs | +53 -31
crates/tm-daemon/src/mcp_user.rs  | +20 -6
```

### `7e9a665` Check agent setup selection and the Devices hint after sign-in recovery

Tested sign-in guidance after a failed health check and switching between client-specific agent instructions.

```text
web/e2e/first-use.spec.ts | +8 -0
web/e2e/parity.spec.ts    | +8 -4
```

### `861405c` Record connector and device decisions with desktop and phone evidence

Recorded the new destinations, retired shortcuts and ten screenshots from isolated browser sessions.

```text
docs/overhaul-decisions.md                      | +6 -0
docs/ui-audit.md                                | +9 -7
docs/ui-shots/05-settings/d-catalog.png         | binary · 119,683 bytes
docs/ui-shots/05-settings/d-connector-setup.png | binary · 85,280 bytes
docs/ui-shots/05-settings/d-devices.png         | binary · 124,728 bytes
docs/ui-shots/05-settings/d-grants.png          | binary · 118,014 bytes
docs/ui-shots/05-settings/d-pairing.png         | binary · 33,641 bytes
docs/ui-shots/05-settings/m-catalog.png         | binary · 56,673 bytes
docs/ui-shots/05-settings/m-connector-setup.png | binary · 48,979 bytes
docs/ui-shots/05-settings/m-devices.png         | binary · 55,400 bytes
docs/ui-shots/05-settings/m-grants.png          | binary · 46,077 bytes
docs/ui-shots/05-settings/m-pairing.png         | binary · 26,540 bytes
```

### `54052b9` Let fresh feeds qualify without social metrics and keep silent scans off the desktop

Ranked feeds without social data by freshness and deferred desktop changes until the watch has something to report.

```text
crates/tm-daemon/src/scheduler.rs    | +18 -17
crates/tm-daemon/src/watch_engine.rs | +37 -5
```

### `f73b195` Discard stale watch results and retain the claimed minute across edits

Rejected stale watch progress before recording results and kept the current scan minute after an edit.

```text
crates/tm-daemon/src/scheduler.rs | +39 -19
```

### `fb6b4dd` Record feed scoring and the remaining watch editor gaps

Recorded the scoring rule, stale scan protection and remaining work on watch editing, preview and delivery.

```text
docs/overhaul-decisions.md | +1 -1
docs/ui-audit.md           | +6 -0
```

### `dc5e39e` Report connector, device and watch checks with per-file changes

Recorded Connectors, Devices and feed scoring results with per-file statistics.

```text
docs/overhaul-progress.md | +192 -2
```

### `dab2120` Persist feed watch definitions and preview filtered matches without consuming items

Accepted structured feed definitions, retained polling state by source, protected watches from accidental conversion and added read-only preview.

```text
crates/tm-daemon/src/api.rs          | +1 -0
crates/tm-daemon/src/api/ops.rs      | +26 -10
crates/tm-daemon/src/scheduler.rs    | +14 -6
crates/tm-daemon/src/watch_engine.rs | +128 -1
web/src/api.ts                       | +25 -2
```

### `d42ed14` Separate feed watches from file changes and preserve bot ownership on edit

Introduced the watch editor, bot ownership, preview results and scan history with create and edit regressions.

```text
web/e2e/watches.spec.ts                      | +98 -0
web/src/components/AssistantWorkspace.tsx    | +1 -0
web/src/components/ComputerRoutinesPanel.tsx | +85 -29
web/src/components/FeedWatchFields.tsx       | +102 -0
web/src/components/Routines.css              | +21 -0
web/src/pages/Routines.tsx                   | +6 -20
```

### `275e53d` Bound feed reads, reject unreadable responses and report partial previews

Used bounded public feed reads for scans and previews, surfaced skipped sources and distinguished valid empty feeds from invalid responses.

```text
crates/tm-daemon/src/scheduler.rs      | +10 -2
crates/tm-daemon/src/watch_engine.rs   | +38 -18
crates/tm-daemon/src/web_access.rs     | +2 -2
web/src/api.ts                         | +1 -1
web/src/components/FeedWatchFields.tsx | +4 -3
```

### `c16a3b5` Open Routines on saved work, restore paused watches and route settings to Computer

Opened Routines on saved work, gave triggers a compact picker, kept section URLs in history and cleared failure backoff on explicit resume.

```text
crates/tm-daemon/src/scheduler.rs            | +11 -1
web/e2e/ops.spec.ts                          | +3 -1
web/e2e/watches.spec.ts                      | +32 -3
web/src/components/ComputerRoutinesPanel.tsx | +141 -156
web/src/components/Routines.css              | +29 -1
web/src/pages/Routines.tsx                   | +23 -61
web/src/router.tsx                           | +5 -0
```

### `42a3cfc` Recover workflow and macro requests and label workflow controls at phone widths

Separated failed workflow and macro requests from empty lists, added retry and confirmation, and labeled workflow controls at phone widths.

```text
web/e2e/watches.spec.ts         | +27 -0
web/src/components/Routines.css | +8 -0
web/src/pages/Routines.tsx      | +76 -83
```

### `5f0c482` Document feed watch setup, testing limits and responsive Routines evidence

Recorded F13 and remaining watch work with eight desktop and phone captures.

```text
docs/overhaul-decisions.md                | +7 -1
docs/ui-audit.md                          | +14 -13
docs/ui-shots/06-routines/d-list.png      | binary · 70,928 bytes
docs/ui-shots/06-routines/d-macros.png    | binary · 60,084 bytes
docs/ui-shots/06-routines/d-watch.png     | binary · 95,202 bytes
docs/ui-shots/06-routines/d-workflows.png | binary · 66,229 bytes
docs/ui-shots/06-routines/m-list.png      | binary · 38,385 bytes
docs/ui-shots/06-routines/m-macros.png    | binary · 29,496 bytes
docs/ui-shots/06-routines/m-watch.png     | binary · 45,557 bytes
docs/ui-shots/06-routines/m-workflows.png | binary · 34,201 bytes
```

### `bea0950` Keep private feed URLs and diagnostics out of synced watch summaries

Limited relay scan data to fields consumed by the phone and filtered older responses in the mobile client.

```text
crates/tm-daemon/src/scheduler.rs    | +2 -4
crates/tm-daemon/src/supabase.rs     | +1 -1
crates/tm-daemon/src/watch_engine.rs | +31 -0
mobile/scripts/mobile-logic.test.mjs | +6 -2
mobile/src/transport/client.ts       | +8 -1
```

### `962dce5` Report watch setup, private relay summaries and full local checks

Recorded the Routines and feed-watch milestone with commit statistics and screenshot checks.

```text
docs/overhaul-progress.md | +106 -2
docs/ui-audit.md          | +2 -0
```

### `e696e8c` Add read-only MCP and HTML watch adapters, independent digests, and routine history

Added read-only MCP connector and ordinary HTML watch adapters with URL fallback, independent digest claiming, cross-kind routine history, and private relay sanitization.

```text
crates/tm-daemon/src/api.rs          | +2 -0
crates/tm-daemon/src/api/ops.rs      | +52 -5
crates/tm-daemon/src/scheduler.rs    | +410 -118
crates/tm-daemon/src/supabase.rs     | +115 -4
crates/tm-daemon/src/watch_engine.rs | +727 -26
```

### `32a9c11` Expose connector sources, HTML pages, digest schedule and cross-kind history in Routines

Exposed connector source selection, HTML page monitoring, expandable filters/digest/caps controls, and cross-kind execution history in Routines.

```text
docs/ui-shots/06-routines/d-watch.png        | binary · 103,127 bytes
docs/ui-shots/06-routines/m-watch.png        | binary · 45,560 bytes
web/e2e/watches.spec.ts                      | +20 -1
web/src/api.ts                               | +20 -2
web/src/components/ComputerRoutinesPanel.tsx | +70 -5
web/src/components/FeedWatchFields.tsx       | +232 -23
web/src/components/Routines.css              | +2 -1
```

### `af0ea2c` Add native mobile routine and feed watch controls with private field stripping

Added routine toggling, run-now, and feed-watch creation in the mobile app while stripping private feed URLs and tokens.

```text
mobile/scripts/mobile-logic.test.mjs | +57 -0
mobile/src/screens/BotsScreen.tsx    | +171 -1
mobile/src/transport/client.ts       | +93 -0
mobile/src/types.ts                  | +20 -0
```

### `c7de04d` Unify Knowledge sections in monochrome, rename Mistakes, and remove pills and hue leaks

Unified Knowledge, Dictionary, Mistakes, and Skills in one monochrome hub with consistent loading/error/empty states and no pills or hue gradients.

```text
web/src/App.tsx                | +3 -9
web/src/pages/Dictionary.tsx   | +41 -32
web/src/pages/Errorography.tsx | +23 -18
web/src/pages/Knowledge.css    | +257 -0
web/src/pages/Knowledge.tsx    | +272 -213
web/src/pages/Skills.tsx       | +28 -17
```

### `27b7709` Make Files single-pane on phones and scale Provider profiles with search and clean rows

Switched Files to single-pane navigation on phones and scaled Provider profiles with filtering, clean rows, and an on-demand Add profile form.

```text
docs/ui-shots/07-knowledge/d-files.png     | binary · 47,551 bytes
docs/ui-shots/07-knowledge/d-knowledge.png | binary · 93,493 bytes
docs/ui-shots/07-knowledge/d-profiles.png  | binary · 108,064 bytes
docs/ui-shots/07-knowledge/m-files.png     | binary · 14,966 bytes
docs/ui-shots/07-knowledge/m-knowledge.png | binary · 50,989 bytes
docs/ui-shots/07-knowledge/m-profiles.png  | binary · 67,108 bytes
web/e2e/knowledge-files.spec.ts            | +125 -0
web/src/files/FilesPanel.tsx               | +60 -33
web/src/pages/Providers.css                | +27 -0
web/src/pages/Providers.tsx                | +91 -31
```

### `7f41097` Rebuild monochrome Orb, wire wake word across all surfaces, and tidy bot tools

Rebuilt Orb in monochrome with bare glyphs and plain status, wired `voice_wake_word` across Orb, composers, bot chat, and mobile, and tidied bot tools.

```text
docs/ui-shots/08-voice/d-orb.png          | binary · 17,782 bytes
docs/ui-shots/08-voice/m-orb.png          | binary · 14,049 bytes
mobile/src/screens/BotsScreen.tsx         | +16 -1
mobile/src/transport/client.ts            | +20 -0
web/e2e/orb-voice.spec.ts                 | +58 -0
web/src/components/AssistantWorkspace.tsx | +66 -29
web/src/components/DictateButton.tsx      | +29 -6
web/src/pages/Orb.css                     | +192 -0
web/src/pages/Orb.tsx                     | +198 -103
```

### `ee09ec9` Scope relayed approvals by project and remove unusable finance.local catalog preset

Tagged relayed approval payloads with project scope and removed the unreachable `finance.local` catalog preset with a regression guard.

```text
crates/tm-daemon/src/mcp_registry.rs | +7 -19
crates/tm-daemon/src/supabase.rs     | +13 -2
```

### `d72c488` Scope mobile relay lists, handle archived and snoozed runs, dedupe notifications, and bound preview polling

Scoped mobile relay lists and approvals to `activeProject`, filtered archived and snoozed runs out of Inbox, deduplicated notifications, and bounded preview startup polling.

```text
mobile/App.tsx                       | +17 -5
mobile/scripts/mobile-logic.test.mjs | +46 -0
mobile/src/runState.ts               | +21 -1
mobile/src/screens/PreviewScreen.tsx | +32 -1
mobile/src/screens/RunsScreen.tsx    | +19 -6
mobile/src/transport/client.ts       | +19 -5
mobile/src/types.ts                  | +1 -0
```

### `544d997` Remove remaining status pills and dirty git hue leak and enforce F20 guard across 14 routes

Replaced remaining status pills and dirty git hue accents and added the 14-route, 3-viewport F20 visual regression suite.

```text
web/e2e/taste-guard.spec.ts                | +95 -0
web/src/App.tsx                            | +2 -2
web/src/components/RunInteractionPopup.tsx | +2 -2
web/src/run/ApprovalDock.tsx               | +1 -1
web/src/run/InteractionCard.tsx            | +1 -1
web/src/run/McpAppFrame.tsx                | +2 -2
web/src/run/MissionLens.tsx                | +2 -2
web/src/run/TelemetryLens.tsx              | +3 -3
web/src/settings/OpsPanels.tsx             | +1 -1
web/src/styles.css                         | +6 -0
```

### `fa3d84c` Extract WatchPollBatch struct to satisfy workspace clippy

Refactored the watch poll result tuple in `scheduler.rs` into a named struct to pass `clippy::type_complexity`.

```text
crates/tm-daemon/src/scheduler.rs | +34 -4
```

### `67fd5de` Separate Project tools disclosures and replace status pills with plain text

Separated Project tools into dev server, Network reach, and Release disclosures with monochrome plain-text status.

```text
web/src/components/ServerControl.tsx | +73 -66
web/src/styles.css                   | +25 -0
```

### `4a44400` Keep boot splash monochrome, hydrate routes in F20 guard, and update parity profile test

Unified pre-hydrate boot splash tokens to pure monochrome, waited for route hydration in `taste-guard.spec.ts`, and updated `parity.spec.ts` for the collapsible profile form.

```text
web/e2e/parity.spec.ts      | +4 -3
web/e2e/taste-guard.spec.ts | +2 -0
web/index.html              | +3 -3
```

### `96f9d2a` Expect pure black background in launch loader e2e test

Aligned the launch loader background assertion in `fixes.spec.ts` with pure black `rgb(0, 0, 0)`.

```text
web/e2e/fixes.spec.ts | +1 -1
```

### `d4520be` Update audit register, decisions, and milestone progress with full green local checks

Updated the audit register, architectural decisions, and milestone progress report with verified local check counts.

```text
docs/overhaul-decisions.md | +18 -7
docs/overhaul-progress.md  | +178 -11
docs/ui-audit.md           | +22 -12
```

### `43c938a` Surface bots, contextual groups, and full destinations in Command Palette

Added Bots ahead of project files in Command Palette, filtered out `.taskmaster/` and `.flow/` internals, removed redundant `"Commands"` hints, and added all primary destinations.

```text
web/e2e/palette.spec.ts | +37 -0
web/src/commands.ts     | +15 -9
web/src/palette.tsx     | +99 -33
```

### `1f58660` Render RunView plan counts and file globs as clean borderless text

Removed boxed pill borders from RunView plan counters, dependency labels, and file glob items.

```text
web/src/pages/RunView.css | +12 -0
```

### `bad7638` Rename Theme Studio and link Settings schedules to Routines

Renamed `Theme Studio` to `Theme & colors` and linked Settings > Operations schedules to Routines.

```text
web/src/pages/Settings.tsx     | +2 -2
web/src/settings/OpsPanels.tsx | +7 -0
```

### `4bb15a0` Keep public site dark mode monochrome and surface quick install and bots overview

Kept public site dark mode monochrome, added an inline quick-install command in the hero, and updated product copy for runs, bots, watches, connectors, and mobile pairing.

```text
docs/ui-shots/09-site/d-site.png | binary · 95,551 bytes
docs/ui-shots/09-site/m-site.png | binary · 36,166 bytes
site/build.mjs                   | +6 -5
site/src/site.css                | +8 -2
site/test.mjs                    | +2 -0
```

## December 19 · Navigation, composer and recovery

The web app reports the current destination to screen readers and keeps room for the run list on short laptops. Opening a menu focuses the current option. Escape returns focus from issue import without clearing the URL. Connection retries share a single in-flight probe, and screen readers hear the connection state without a countdown every second.

The phone’s Devices screen reports measured latency only. Removing a pairing has its own confirmation, separate from switching computers. Touch feedback changes opacity without scaling controls.

A Chrome fixture run measured 5–33 ms from a simulated keystroke to the updated editor and 101 ms from clicking Inbox to its waiting heading. These are local samples from the web app.

## December 19 · Computer, conversations and review

Direct connections and relay snapshots now report the same display and input capabilities. The native Computer screen puts waiting requests first, opens the owning conversation and shows local instructions for Wayland permissions. Desktop input requires a recent image from the current request. Typing into the computer requires a direct connection.

Bot conversations offer recovery for missing sessions and keep handoff errors visible in fullscreen. Run transcripts keep the reader’s place when they scroll away from live output. Keyboard users can navigate Settings search results and radio groups. Inbox distinguishes a failed decision from a successful decision followed by a failed refresh, so users can refresh without submitting twice.

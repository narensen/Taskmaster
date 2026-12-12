# Taskmaster overhaul · local milestone report

The baseline is `163a1c1`. All commits are local. The numbered directories contain real Chromium screenshots at 1440 × 900 and 390 × 844 from isolated projects. The phone column shows the web app. Device testing is still due.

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

[Phone navigation](ui-shots/02-start/m-drawer.png) · [Phone tools](ui-shots/02-start/m-tools.png) · [Issue register](ui-audit.md) · [Decisions](overhaul-decisions.md)

## Verification through milestone 02

Workspace Clippy passed with warnings denied. All 1,018 workspace tests passed. The web build, type check and lint passed. The public site passed four browser tests. The Expo app passed 18 logic tests, both type checks and Android and iOS exports. Tauri passed an all-targets Cargo check using the local debug sidecar. All 118 enabled web browser tests passed. Six release screenshot tasks are opt-in and were skipped.

Hosted CI, signed installers, live provider accounts and physical phones are unverified. Changes in later milestones are partial. Review the register for individual issue status.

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

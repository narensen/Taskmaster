# Taskmaster product overhaul

Started 12 December 2026 at 163a1c1. The supplied audit is the baseline and issue register. The original 116 images were absent from this checkout. New screenshots come from isolated daemons with disposable projects and scripted providers. Keep a running record below and in the audit. Do not treat earlier plans as proof of implementation.

## Walkthrough

I ran the built client with the real daemon and scripted fixture in Chrome. The production build stopped on the legacy SSE type, so the initial walkthrough used Vite directly. I opened the signed-out form, Home, project composer, run and inspector views, bots, chat, Computer, routine kinds, Files, all Knowledge routes, Reviews, Providers, Connect, Settings categories, pairing, Orb and missing routes. I created a real fixture race and an interactive share. At 390 × 844 most project pages were 559px wide, and the run was 619px wide. Home scrolled its own heading out of view on focus. Connection crashed at both widths on an empty project. The site passed its initial four browser checks. Subagent and review detail error paths were exercised. Successful subagent, native, provider and device flows still need proof. No Android device was attached.

The product is hardest to use where it asks people to manage its machinery before they can state a goal. A user starting a project should see the destination, a place to write, the model and the way to start. A user coming back should see work requiring a decision, then recent work. Opening a run or chat should preserve the space to read it.

## Navigation and language

- Home owns starting work. Choose a new project, a repository to clone, or the current project. Keep a direct link for the current project and one shared composer. Preserve race, templates, cost, worktree and permission choices without laying them all out at once.
- Inbox owns decisions. Show what needs attention, its source, the exact action and the result. Keep deep links into the original run or conversation. Never send an outbound draft without explicit approval of the reviewed content.
- Runs belong to a project. A run has a plan, work by agents, changes and checks. Use one changes view, an on-demand file or preview panel and a compact progress summary. Keep comparison, handoff, cost and recovery available. The sidebar holds recent work. Search and explicit split view replace navigation history tabs.
- Bots owns assistants and conversations. Computer access is a capability. A bot can produce a document, create a task, propose a routine or request input. Keep the built-in Taskmaster bot and existing IDs. Translate legacy route and storage names at boundaries.
- Routines owns schedules, triggers, file changes and feed watches. A watch scans sources and can draft a reply. A file trigger observes a path. Each needs a last result, next run and history, including quiet scans.
- Knowledge owns project context, rules, dictionary, mistakes and skills. Reviews owns independent reviews and issues. Files opens the project tree.
- Models configures providers and their models. Connectors gives bots access to services. Devices pairs phones and hosts. Outside agents call Taskmaster in the opposite direction. Settings holds preferences, access, limits, maintenance and help.
- Small screens keep the current location and one menu in the top bar. Use the same destination names across phone and desktop. Keep utilities reachable by touch and keyboard. No automatic workspace tabs.

## Connection decisions

Keep existing device URLs and route old MCP settings links to Connectors. Use Devices for access to this host and Connectors for services a bot can call. Pairing and revocation come before advanced remote access. The GitHub workflow shortcut was removed because the copied workflow lacked both an installed review binary and its required PR number.

A connector is connected only after a successful tool check. Results expire after 15 minutes. A visible catalog refreshes the local list once per minute without launching external tools. A bot must have an active grant when using a tool or executing an approved draft. Grant changes compare the last observed list so a stale editor cannot restore access. Read-only decisions depend on the project, connector identity and schema. Earlier name-only decisions require explicit review again. Local child processes have independent queues and a 30-second exchange limit.

## Routines and watches

Saved work comes first. Open one editor from Routines or the bot drawer. The selected bot owns new watches. Keep the wire values `watch` for File change and `feed` for Feed watch so older saved routines still work. Reject a downgrade that would discard an existing watch. Apply saved polling state by source identity while holding the scheduler lock. Explicitly resuming a watch clears failure backoff.

Preview reads public feeds and read-only connector sources without calling a model or updating the seen store. Report skipped and failed sources separately. History loads cross-kind executions on demand (`GET /api/computer/routines/history`) and expands per-watch scan history when requested. Source adapters cover RSS, Atom, JSON Feed, ordinary HTML pages (`kind: "url"`), and read-only MCP connector tools (verified against bot grant, connector health, and read-only classification, falling back to `url` when a connector needs sign-in or is unreachable). Digests claim independently at `digest_times` outside scan cron, deferring during `quiet_hours` and restoring held items if delivery fails. Private feed URLs, `watch_path`, `webhook_token`, and raw backoff errors stay off cloud relay snapshots.

## Visual and interaction rules

Use a neutral black canvas with thin separators, high-contrast text and restrained hover and focus states. Use Geist for interface text and Ubuntu Mono for code and paths. Use type size, weight, alignment and spacing for hierarchy. Bare glyphs have a generous hit area. Status is plain text. Keep the composer centred and prominent. Keep fields and full messages readable at 320px. Reserve horizontal scrolling for local code and data views. Sheets and dialogs must fit the dynamic viewport, scroll internally, support Escape and return focus. Give empty states a useful action. A failed request must settle with a specific recovery action and preserve unsent work.

Prefer incremental state over polling. Document frequency × cardinality before adding hot-path work. Keep long collections virtualized. Keep secrets on the host and the daemon local-first. New server persistence or synchronization uses Neon Postgres with versioned migrations. Preserve compatible clients during any transition. Voice remains opt-in, with local processing and text-only sync. Do not publish or exercise real outbound sends in fixtures.

## Delivery order and acceptance

1. Restore the build and lint checks. Fix transport types, fresh-project failures and setup copy. Add regressions before marking F1 or F11 fixed.
2. Rebuild the shell, Home and start flow. Resolve F5–7 and F10. Check both themes, keyboard and touch, drawer, split, terminal, dialogs, long names and provider setup.
3. Make work legible. Fix machine-file counts, clipped run content, empty panels and misleading check results. Exercise race, share, subagents and review with fixtures (F8, F9, F18). Recheck C1–6 and P1–6 against actual tests, including output recovery and budget pauses.
4. Unify bots and Inbox (F3, F12, F14, F15, F17). Test failure and retry, name collisions, capability preservation, handoffs, approvals, offers and exact draft edits.
5. Consolidate Models, Connectors, Devices, Settings and Knowledge (F4, F16). Verify the three MCP transports from setup to invocation, per-bot grants, vault storage, read-only overrides and OAuth. Resolve remaining duplication and error states.
6. Deliver watch creation, preview, scheduling and history (F13). Test adapter selection, filtering, budgets, deduplication, quiet runs, digests, recovery and draft delivery against the bots plan. Require a sustained run before closing the watch milestone.
7. Complete voice, Orb, pairing, mobile and Tauri parity (F2, F19). Test interruption during work, offline states and phone approval. Keep native clients in sync with each earlier contract change.
8. Verify the public install and upgrade path, accessible navigation, error states, latency and long lists. Enforce monochrome, bare glyphs, plain status and overflow in tests throughout delivery (F20). Check every item in audit sections 1–3 and every plan acceptance criterion.

For each milestone record fixed and outstanding items, small local commits with per-file additions and removals, checks and desktop/phone screenshots. Run workspace Clippy with warnings denied, workspace tests, web build, lint, Playwright, site checks, mobile logic and type checks, and Tauri checks. Local checks and hosted CI have separate results. Never push or create a PR without an instruction to do so. Resume from the first unfinished acceptance criterion, inspect git status and leave unrelated edits alone.

## Run views and evidence

Keep the five shortcuts and saved links stable. Plan explains dependencies, Activity holds the transcript and checkpoints, Agents follows participants, Review starts at the changed files and Usage explains cost. Open file tools on demand. Review owns the current diff at run and unit scope. Attempts in the side panel shows saved worker history. Keep a link from the independent review report to the run changes. Show a single confirmed Undo and preserve unsaved file edits. Use the recorded verdict for each check. A tool request or successful merge cannot establish a pass. Generated plan data stays in the transcript. Run the Python integrations with `TM_REQUIRE_PY_TESTS=1` in CI and report missing local prerequisites by name.

## Knowledge, Files, Voice, Mobile & Visual Guard

- Knowledge owns Atlas, Policy-as-Code, Rules & Pack, Dictionary, Mistakes (formerly split as Errorography), and Skills inside one monochrome hub; legacy `/dictionary`, `/errorography`, and `/skills` paths route into the matching tab while preserving `/knowledge` tab switching.
- Files switches to a single-pane tree↔viewer layout on phones with an explicit `← Files` back action and retryable directory errors.
- Provider profiles scale with search filtering (>4 profiles), two-line rows, neutral key status, and an on-demand `Add profile` form.
- Orb runs on pure monochrome black with bare glyph controls, plain-text status, visible mic and hands-free controls, and `voice_wake_word` wired uniformly across Orb, Home/Run composers, bot chat, and mobile.
- Mobile relay lists and approvals scope to `activeProject`, exclude archived and active snoozed runs from Inbox, deduplicate live run progress by `runProgressKey`, guard notification callbacks against host switches, and bound preview startup polling. Unusable placeholder catalog presets (`.local`, `.internal`, `localhost`, `example.*`) are blocked by test.
- Project tools (`ServerControl`) separates dev server & scripts, collapsible Network reach, and Release disclosures with plain-text status.
- `web/e2e/taste-guard.spec.ts` guards F20 across all 14 primary routes at 1440px, 390px, and 320px (zero overflow, zero boxed status pills, zero decorative icon tiles, zero dark-mode hue accents, including the pre-hydrate boot splash).

## Findings verified and remaining external limits

- Run recovery and evidence. The locked and occupied worktree regressions preserve uncommitted drafts (56b3b12). The strict workspace suite (`TM_REQUIRE_PY_TESTS=1`) exercises relocated Git recovery and repair, scoped test selection, the 2× estimate pause, timed-out verdicts, compact previews, sandbox venv links, cross-unit imports, mutation warnings and skipped-check explanations.
- Bot decisions and connectors. Inbox combines project run decisions with one paged machine-wide bot feed. Send compares the full reviewed payload with the stored request. Pooled connectors are checked at point of use, and unusable `.local` catalog entries are removed (`ee09ec9`).
- Watches. Feed, HTML page, and read-only MCP adapters dispatch per source with automatic URL fallback, independent `digest_times` claiming outside scan minutes, quiet-hours deferral, delivery rollback, cross-kind history, and stripped relay snapshots (`e696e8c`, `32a9c11`, `af0ea2c`).
- Phone. Relay lists and approvals scope to `activeProject`, archived/snoozed runs stay out of Inbox, notifications deduplicate and guard against host switches, and preview startup polling is bounded (`ee09ec9`, `d72c488`).
- Unverified external environments: hosted GitHub Actions CI, physical Android/iOS hardware, signed desktop installers, live third-party OAuth/provider accounts, live Supabase migrations, and sustained multi-hour live watch soaks.

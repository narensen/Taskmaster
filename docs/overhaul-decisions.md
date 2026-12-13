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

Preview reads public feeds without calling a model or updating the seen store. Report skipped and failed sources separately. History loads only when expanded. The first editor covers RSS, Atom and JSON Feed. Connector polling and delivery remain separate acceptance steps.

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

## Findings to verify in the remaining work

- Run recovery and evidence. The locked and occupied worktree regressions now preserve uncommitted drafts (56b3b12). The strict workspace suite exercised relocated Git recovery and repair, scoped test selection, the 2× estimate pause, timed-out verdicts and compact previews. It also exercised sandbox venv links, cross-unit imports, mutation warnings and skipped-check explanations. Check remaining C1–6 and P1–6 criteria, especially explicit waivers, historical timeouts, real preview sizes and click coordinates. A scripted replay does not establish a live provider result.
- Bot decisions. Inbox combines project run decisions with one paged machine-wide bot feed. Send compares the full reviewed payload, including recipients and message arguments, with the stored request. Older clients and relay snapshots with redacted arguments require a fresh review on a current direct client. A failed edit, offer or delivery must keep the item actionable. Verify pooled connectors at the point of use and remove unusable catalog entries.
- Watches. Create and edit preserve the URL feed specification. Dispatch each source to its own adapter. Freshness alone ranks articles without engagement data. Treat a first-seen undated item as one hour old, below a newly dated article and above the default alert threshold. Test preview without deduplication writes, scheduling outside scan minutes and delivery retries. Keep private pages and watch URLs local unless explicitly shared.
- Phone. Scope lists and approvals to the same relay project as mutations, handle archived and snoozed runs, deduplicate notifications across refreshes and bound preview startup polling. Exercise switching hosts during a pending action.

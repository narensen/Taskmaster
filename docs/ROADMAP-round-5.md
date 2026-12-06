# Taskmaster Roadmap — Round 5: Universal Coding Harness, Oracle ARM VM & React Native Mobile

Written 2026-12-06. Follows Rounds 1–3 ([ROADMAP.md](ROADMAP.md)) and expands Taskmaster into a cross-platform, protocol-first coding harness with always-on Oracle ARM64 VM hosting and a React Native mobile companion.

## Strategic Position

Taskmaster already has a deeper verification and systems engine than competing open-source harnesses:
- Local hybrid code graph + blast radius + taint (`crates/tm-flow`)
- Contract-first parallel worktrees, ownership globs, cross-page import checks, Red/Green proof gate, supply-chain checks, and Policy-as-Code (`crates/tm-core`, `crates/tm-verify`, `crates/tm-daemon`)
- Per-model Errorography, Playbooks, stratified scorecard auto-routing, Code Mode warm Node+LSP sandbox, Best-of-N racing, H3 zero-downtime agent holder, and Live Preview DOM Design Mode

Round 5 removes the adoption blockers in front of that engine and builds the ecosystem chokepoints.

---

## Phase 1: Unblock, Sharpen & Oracle ARM64 Readiness

1. **Cross-platform core & OS sandboxing**
   - Replace `/dev/urandom` in `crates/tm-daemon/src/secret.rs` with `ring::rand::SystemRandom` (unblocks Windows boot).
   - Add macOS Seatbelt (`sandbox-exec`) support in `crates/tm-harness/src/sandbox.rs` alongside Linux `bwrap`, and stop `AcpHarness` from unconditionally invoking `bwrap` on macOS/Windows.
   - Add graceful ACP `session/cancel` notifications and allow private Tailscale (`100.64.0.0/10`) HTTP URLs in `crates/tm-daemon/src/mesh.rs`.
2. **Oracle Cloud Always-Free ARM64 VM (`Ampere A1`, 4 OCPUs / 24 GB RAM) & Packaging**
   - Add `aarch64-linux` release tarball job in `.github/workflows/release.yml` and ship `tm-flow` across `install.sh`, `install-release.sh`, `uninstall-release.sh`, and release tarballs.
   - Fix `scripts/taskmaster.service` and `scripts/com.taskmaster.daemon.plist` so they pass a valid workspace path and resolve `~/.local/bin/tm-daemon`.
   - Ship `deploy/oracle-arm/` (`cloud-init.yaml`, `setup-oracle-vm.sh`, `README.md`) + `scripts/install-online.sh` for 1-command Oracle Free-Tier ARM64 VM provisioning with `tm-daemon`, `tm-flow`, `bwrap`, `tailscale`, hardened firewall, systemd unit, and QR pairing for mobile.
   - Expand `crates/tm-daemon/src/supabase.rs` cloud relay commands with direct coding parity (`project.list`, `project.open`, `files.tree`, `files.read`, `run.diff`, `run.pr`, `run.merge`, `run.undo`, `run.fork`, `run.rewind`, `run.switch_roles`, `swarm.*`).
3. **Surgical Web & Desktop Diet + Unified Highlighted Split Diff**
   - Keep `BotScene3D` (Three.js) strictly lazy-loaded for large 3D stages; render compact sidebar badges (`<= 28px`) with zero-WebGL SVG/CSS so coding routes run zero WebGL loops.
   - Remove `@pierre/diffs/react` (12 MB of unused Shiki grammars + hardcoded dark mode) and introduce shared `<CodeDiff />` (`web/src/components/CodeDiff.tsx`) backed by `web/src/files/highlight.ts` with Unified & Split modes, dark/light theme support, and word-level intraline highlights across `FilesPanel`, `DiffTab`, and `ReviewLens`.
   - Fix `/phone` 404 route, `RunView` lens keybinding order (`1..5`), `Skills.tsx` silent URL hijacking, stale `Settings.tsx` copy, hard zoom lock (add `fontScale` in Appearance), desktop tray left-click (open main window), and add a `TitleBar` project switcher trigger.

---

## Phase 2: Protocol Dominance, Multi-Repo Concurrency & Mobile Backend

1. **Bidirectional ACP Hub (`tm acp` Server + Universal ACP Client Registry)**
   - Plug in any ACP agent (`gemini`, `cursor-agent`, `kiro`, `pi`, `goose`, custom commands) with ACP `fs/*` + `terminal/*` capability brokering and dynamic `configOptions`.
   - Expose Taskmaster's orchestrated engine as an ACP Server (`tm acp`) so Zed, JetBrains, Neovim, VS Code, and Android Studio run Taskmaster natively inside any IDE.
2. **Native Rust Agent (`tm-agent`) + `models.dev` Catalog + Local LLMs**
   - Evolve `crates/tm-harness/src/openrouter.rs` into a provider-agnostic native loop supporting Anthropic, OpenAI, Gemini, OpenRouter, Ollama, vLLM, LM Studio, Bedrock, Vertex, Azure, and custom OpenAI-compatible endpoints with resumable JSONL sessions, shell/Code Mode tools, and enforced `PermissionGate` on MCP calls.
3. **True Multi-Project Daemon Registry + Copy-on-Write Worktrees**
   - Replace single `App::project_slot` (`409 Conflict` lockout) with concurrent per-project runtimes (`DashMap<ProjectId, Arc<ProjectCtx>>`) so an Oracle VM or workstation serves multiple repos concurrently.
   - Sub-second Copy-on-Write worktree provisioning (`clonefile` on APFS, `cp --reflink=auto` on Linux Btrfs/XFS) for `node_modules/`, `target/`, `.venv/`, plus `.env*` copying.
4. **React Native Mobile App Companion (`mobile/`, Expo / React Native)**
   - 3-tier smart auto-connect: Direct LAN/Tailscale HTTP+SSE+WS (`<25ms`) → E2E-encrypted WebSocket / Realtime relay → Supabase durable command queue + APNs/FCM actionable lock-screen notifications.
   - Repo-aware push-to-talk voice steering (`.flow` symbol hints), iOS Live Activities / Android ongoing progress, card-based `.flow` diff review, live app preview WebView with touch Design Mode, and Laptop ↔ Oracle VM machine switcher + lid-close handoff.

---

## Phase 3: Own Code Review & Terminal Workflows

1. **Graph-Backed PR Change-Stack Tour & Blast-Radius `ReviewLens 2.0`**
   - Partition diffs/PRs into ordered review layers (`Contracts → Core → UI → Tests`) with `.flow` reverse-dependency blast-radius graphs, taint/supply-chain risk badges, hunk accept/revert, and inline file editing.
2. **Interactive Git Workbench, Auto-Stacked PRs & Headless `tm-review` GitHub Action**
   - Turn `GitChip` into a full branch/staging/commit/stash/conflict workbench; push multi-phase runs as stacked PRs; ship an official GitHub Action (`tm-review --sarif --post-pr` + `@taskmaster fix`).
3. **Native Rust Interactive TUI (`crates/tm-tui`, `ratatui`) + Split-Pane Desktop Workspace**
   - Sub-10ms terminal interface over daemon SSE alongside multi-tab & split-pane web/desktop views and inline voice dictation in the coding composer.

---

## Phase 4: Moat, Mesh & Ecosystem Gravity

1. **Lossless Cross-Harness Handoff + Smart Context Compaction + Branching Session Tree**
2. **Remote Runner Mesh ("Self-Hosted Orbs") + Authenticated Live Preview Portals + `tm share` Trajectory Links**
3. **Deterministic Lifecycle Hooks (`taskmaster.yaml`), `.claude-plugin` / `SKILL.md` Compatibility, Streamable HTTP/OAuth MCP Hub & `@taskmaster/sdk`**
4. **Real `tm eval` Benchmark Runner (SWE-bench Lite / Terminal-Bench) + Opt-In "Open Errorography" Network via `tm-commons`**

# Taskmaster Mobile Companion (`mobile/`)

Expo / React Native (TypeScript) companion app for steering Taskmaster runs from iOS and Android across both your laptop and an always-on Oracle Cloud Always-Free ARM64 VM.

## Architecture

- **3-Tier Smart Auto-Connect (`src/transport/client.ts`):**
  1. **Tier 1 · Direct LAN / Tailscale (`<25ms`):** Concurrently probes LAN & Tailscale (`100.64.0.0/10` / `*.ts.net`) `/api/health`, then connects over direct HTTP + incremental SSE with `X-Taskmaster-Project` multi-project scoping.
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

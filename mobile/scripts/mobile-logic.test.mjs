import test from "node:test";
import assert from "node:assert/strict";
import { parseUnifiedDiff, classifyFlowLayer, detectRiskTag } from "../src/components/diffParser.ts";
import { parseDesignMessage, formatDesignSteeringNote } from "../src/components/PreviewDesignBridge.ts";
import {
  parsePairingUri,
  isTailscaleHost,
  probeMachineTier,
  detectLidCloseFailover,
} from "../src/store/machineLogic.ts";
import { buildRepoSymbolIndex, groundVoiceTranscript } from "../src/voice/symbolGrounding.ts";

test("parsePairingUri parses taskmaster:// deep links, Tailscale URLs, and Oracle VM JSON", () => {
  const ts = parsePairingUri("http://100.88.12.5:8737/pair#code=ABCD-1234");
  assert.ok(ts);
  assert.equal(ts.tailscaleUrl, "http://100.88.12.5:8737");
  assert.equal(ts.directUrl, undefined);
  assert.equal(ts.code, "ABCD-1234");

  const deep = parsePairingUri(
    "taskmaster://pair#name=OracleVM&role=oracle-vm&tailscale=100.64.1.9:8737&code=XYZ&supabase_url=https://abc.supabase.co&machine_id=vm-1"
  );
  assert.ok(deep);
  assert.equal(deep.name, "OracleVM");
  assert.equal(deep.role, "oracle-vm");
  assert.equal(deep.tailscaleUrl, "http://100.64.1.9:8737");
  assert.equal(deep.supabaseMachineId, "vm-1");

  const jsonPayload = parsePairingUri(
    JSON.stringify({
      name: "OCI-ARM64",
      role: "oracle-vm",
      tailscale_url: "http://100.100.1.2:8737",
      token: "tok-123",
    })
  );
  assert.ok(jsonPayload);
  assert.equal(jsonPayload.token, "tok-123");
  assert.equal(isTailscaleHost("http://100.64.0.1:8737"), true);
  assert.equal(isTailscaleHost("http://192.168.1.5:8737"), false);
});

test("probeMachineTier prefers direct LAN/Tailscale and falls back to Supabase Realtime", async () => {
  const directRes = await probeMachineTier(
    {
      id: "m1",
      name: "VM",
      role: "oracle-vm",
      tailscaleUrl: "http://100.64.1.2:8737",
      supabaseUrl: "https://x.supabase.co",
      supabaseAnonKey: "anon",
      supabaseMachineId: "vm-1",
      tier: "offline",
      online: false,
    },
    async (url) => {
      if (String(url).includes("100.64.1.2")) {
        return new Response(JSON.stringify({ ok: true }), { status: 200 });
      }
      throw new Error("unreachable");
    }
  );
  assert.equal(directRes.tier, "direct");
  assert.equal(directRes.online, true);
  assert.equal(directRes.activeEndpoint, "http://100.64.1.2:8737");

  const relayRes = await probeMachineTier(
    {
      id: "m2",
      name: "VM",
      role: "oracle-vm",
      directUrl: "http://192.168.1.99:8737",
      supabaseUrl: "https://x.supabase.co",
      supabaseAnonKey: "anon",
      supabaseMachineId: "vm-1",
      tier: "offline",
      online: false,
    },
    async (url) => {
      if (String(url).includes("supabase.co")) {
        return new Response(JSON.stringify([{ machine_id: "vm-1", online: true }]), { status: 200 });
      }
      throw new Error("lan unreachable");
    }
  );
  assert.equal(relayRes.tier, "realtime");
  assert.equal(relayRes.online, true);
});

test("detectLidCloseFailover triggers handoff prompt when laptop drops while Oracle VM is online", () => {
  const laptop = {
    id: "lap",
    name: "ThinkPad",
    role: "laptop",
    tier: "offline",
    online: false,
  };
  const oracleVm = {
    id: "oci",
    name: "Oracle ARM64 VM",
    role: "oracle-vm",
    tier: "direct",
    online: true,
  };
  const failover = detectLidCloseFailover(laptop, true, [laptop, oracleVm]);
  assert.ok(failover);
  assert.equal(failover.targetVm.id, "oci");
  assert.match(failover.message, /Oracle ARM64 VM/);
  assert.equal(detectLidCloseFailover(laptop, false, [laptop, oracleVm]), null);
});

test("groundVoiceTranscript attaches matched repository file hints", () => {
  const idx = buildRepoSymbolIndex([
    "web/src/components/CodeDiff.tsx",
    "crates/tm-daemon/src/acp_server.rs",
    "README.md",
  ]);
  const grounded = groundVoiceTranscript(
    "Update code diff to tighten padding and fix acp server cancel handling",
    idx
  );
  assert.deepEqual(grounded.matchedPaths, [
    "web/src/components/CodeDiff.tsx",
    "crates/tm-daemon/src/acp_server.rs",
  ]);
  assert.match(grounded.text, /`web\/src\/components\/CodeDiff\.tsx`/);
  assert.match(grounded.text, /`crates\/tm-daemon\/src\/acp_server\.rs`/);
});

test("parseUnifiedDiff classifies layers, risk tags, and sorts Contracts -> Core -> UI -> Tests", () => {
  const sample = [
    "diff --git a/web/src/App.tsx b/web/src/App.tsx",
    "--- a/web/src/App.tsx",
    "+++ b/web/src/App.tsx",
    "@@ -1,2 +1,3 @@",
    " export function App() {",
    "+  return <div>Hello</div>;",
    " }",
    "diff --git a/crates/tm-core/src/types.rs b/crates/tm-core/src/types.rs",
    "--- a/crates/tm-core/src/types.rs",
    "+++ b/crates/tm-core/src/types.rs",
    "@@ -10,2 +10,2 @@",
    "-pub struct Old;",
    "+pub struct New;",
    "diff --git a/crates/tm-daemon/src/auth.rs b/crates/tm-daemon/src/auth.rs",
    "--- a/crates/tm-daemon/src/auth.rs",
    "+++ b/crates/tm-daemon/src/auth.rs",
    "@@ -5,1 +5,2 @@",
    " pub fn check() {",
    "+  // verified",
    " }",
    "diff --git a/web/e2e/smoke.spec.ts b/web/e2e/smoke.spec.ts",
    "--- a/web/e2e/smoke.spec.ts",
    "+++ b/web/e2e/smoke.spec.ts",
    "@@ -1,1 +1,2 @@",
    " test('ok', () => {});",
    "+test('more', () => {});",
  ].join("\n");

  const cards = parseUnifiedDiff(sample);
  assert.equal(cards.length, 4);
  assert.deepEqual(
    cards.map((c) => c.layer),
    ["Contracts", "Core", "UI", "Tests"]
  );
  assert.equal(cards[1].path, "crates/tm-daemon/src/auth.rs");
  assert.equal(cards[1].riskTag, "Security");
  assert.equal(cards[0].additions, 1);
  assert.equal(cards[0].deletions, 1);
  assert.equal(classifyFlowLayer("Cargo.toml"), "Config");
  assert.equal(detectRiskTag(".env.local"), "Secret / Env");
});

test("PreviewDesignBridge parses selection payload and formats grounded note", () => {
  const parsed = parseDesignMessage(
    JSON.stringify({
      type: "design_select",
      selector: "main > button.primary",
      tag: "button",
      text: "Approve Plan",
      classes: ["primary"],
      rect: { x: 16, y: 420, width: 140, height: 44 },
    })
  );
  assert.ok(parsed);
  assert.equal(parsed.selector, "main > button.primary");
  const note = formatDesignSteeringNote(parsed, "Increase tap target height to 48px");
  assert.match(note, /main > button\.primary/);
  assert.match(note, /140x44/);
  assert.match(note, /Increase tap target height to 48px/);
  assert.equal(parseDesignMessage('{"type":"other"}'), null);
});

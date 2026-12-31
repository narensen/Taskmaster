import test from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import * as moduleApi from "node:module";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

// Resolve extensionless TypeScript imports (like `../store/machineLogic`) when running `.ts` sources directly under Node ESM.
if (typeof moduleApi.registerHooks === "function") {
  moduleApi.registerHooks({
    resolve(specifier, context, nextResolve) {
      if (
        (specifier.startsWith("./") || specifier.startsWith("../")) &&
        !/\.[a-z0-9]+$/i.test(specifier) &&
        context.parentURL?.startsWith("file://")
      ) {
        const candidate = resolve(dirname(fileURLToPath(context.parentURL)), `${specifier}.ts`);
        if (existsSync(candidate)) {
          return nextResolve(`${specifier}.ts`, context);
        }
      }
      return nextResolve(specifier, context);
    },
  });
}

import { parseUnifiedDiff, classifyFlowLayer, detectRiskTag } from "../src/components/diffParser.ts";
import { parseDesignMessage, formatDesignSteeringNote } from "../src/components/PreviewDesignBridge.ts";
const {
  parsePairingUri,
  scanOffer,
  isTailscaleHost,
  probeMachineTier,
  detectLidCloseFailover,
  redactPairingInput,
  signInSupabasePhone,
  claimPhonePairing,
  ensureSupabaseSession,
  joinRoutes,
  learnRoad,
} = await import("../src/store/machineLogic.ts");
import { buildRepoSymbolIndex, groundVoiceTranscript } from "../src/voice/symbolGrounding.ts";
import { classifySpokenTurn, formatVoiceStateLine, speakable, speechPieces, splitSpeechSentences as mobileSplitSpeechSentences } from "../src/voice/voiceRouting.ts";
import {
  classifySpokenTurn as webClassifySpokenTurn,
  speakable as webSpeakable,
  speechPieces as webSpeechPieces,
  splitSpeechSentences,
} from "../../web/src/voiceRouting.ts";
import {
  HANDOFF_FRAME_MAX_AGE_MS,
  freshDesktopFrame,
  SECRET_HANDOFF_NOTICE,
  freshFrameEligible,
  handoffComposerAction,
  handoffOptionAction,
  handoffReplyAction,
  handoffReturnAction,
  handoffScope,
  handoffStillCurrent,
  handoffView,
  sessionConversation,
  sessionOpenRequest,
  shouldResetHandoffInput,
} from "../src/handoff.ts";
const { TaskmasterClient } = await import("../src/transport/client.ts");

test("TaskmasterClient pairSupabasePhone stores the session and not the password", async () => {
  const password = "pw-fake-1";
  const client = new TaskmasterClient(
    {
      id: "m-pair",
      name: "ThinkPad",
      role: "laptop",
      supabaseUrl: "https://abc.supabase.co",
      supabaseAnonKey: "sb_publishable_test",
      supabaseMachineId: "mach-9",
      tier: "offline",
      online: false,
    },
    async (url, init) => {
      const target = String(url);
      if (target.includes("grant_type=password")) {
        return new Response(
          JSON.stringify({ access_token: "access-1", refresh_token: "refresh-1", expires_in: 3600 }),
          { status: 200 }
        );
      }
      if (target.includes("claim_phone_pairing")) {
        assert.equal(init?.headers?.Authorization, "Bearer access-1");
        return new Response(JSON.stringify({ ok: true }), { status: 200 });
      }
      if (target.includes("/rest/v1/tm_machines")) {
        return new Response(JSON.stringify([{ id: "mach-9", online: true }]), { status: 200 });
      }
      return new Response("[]", { status: 200 });
    }
  );
  const paired = await client.pairSupabasePhone({
    email: "phone@example.com",
    password,
    code: "ABCD-9999",
  });
  assert.equal(paired.supabasePhoneToken, "access-1");
  assert.equal(paired.supabaseRefreshToken, "refresh-1");
  assert.equal(JSON.stringify(paired).includes(password), false);
  const probed = await client.refreshTier();
  assert.equal(probed.online, true);
  assert.equal(probed.tier, "realtime");
});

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

test("parsePairingUri decodes a Supabase #pair= link and redacts the password", () => {
  const password = "pw-fake-1";
  const payload = {
    v: 1,
    url: "https://abc.supabase.co",
    anonKey: "sb_publishable_test",
    machineId: "mach-9",
    machineName: "ThinkPad",
    email: "phone@example.com",
    password,
    code: "ABCD-9999",
  };
  const encoded = Buffer.from(JSON.stringify(payload)).toString("base64url");
  const link = `http://192.168.1.20:8737/phone#pair=${encoded}`;
  const parsed = parsePairingUri(link);
  assert.ok(parsed);
  assert.equal(parsed.supabaseUrl, "https://abc.supabase.co");
  assert.equal(parsed.supabaseAnonKey, "sb_publishable_test");
  assert.equal(parsed.supabaseMachineId, "mach-9");
  assert.equal(parsed.name, "ThinkPad");
  assert.equal(parsed.role, "laptop");
  assert.equal(parsed.email, "phone@example.com");
  assert.equal(parsed.password, password);
  assert.equal(parsed.code, "ABCD-9999");
  assert.equal(parsed.directUrl, "http://192.168.1.20:8737");
  const shown = redactPairingInput(link);
  assert.equal(shown, "http://192.168.1.20:8737/phone#pair=…");
  assert.equal(shown.includes(password), false);
  assert.equal(shown.includes(encoded), false);

  const padded = Buffer.from(JSON.stringify(payload)).toString("base64");
  const deep = parsePairingUri(`taskmaster://pair#pair=${padded}`);
  assert.ok(deep);
  assert.equal(deep.supabaseMachineId, "mach-9");
  assert.equal(deep.directUrl, undefined);
  assert.equal(redactPairingInput(`taskmaster://pair#pair=${padded}`).includes(password), false);
});

test("Supabase sign-in claims the phone and an empty relay probe stays offline", async () => {
  const password = "pw-fake-1";
  const calls = [];
  const fetchImpl = async (url, init) => {
    const target = String(url);
    calls.push({ url: target, method: init?.method, headers: init?.headers, body: init?.body });
    if (target.includes("grant_type=password")) {
      const sent = JSON.parse(String(init?.body));
      assert.equal(sent.email, "phone@example.com");
      assert.equal(sent.password, password);
      return new Response(
        JSON.stringify({ access_token: "access-1", refresh_token: "refresh-1", expires_in: 3600 }),
        { status: 200 }
      );
    }
    if (target.includes("claim_phone_pairing")) {
      assert.equal(init?.headers?.Authorization, "Bearer access-1");
      assert.equal(init?.headers?.apikey, "sb_publishable_test");
      const sent = JSON.parse(String(init?.body));
      assert.equal(sent.p_machine_id, "mach-9");
      assert.equal(sent.p_code, "ABCD-9999");
      return new Response(JSON.stringify({ ok: true, phone_id: "ph-1" }), { status: 200 });
    }
    if (target.includes("grant_type=refresh_token")) {
      return new Response(
        JSON.stringify({ access_token: "access-2", refresh_token: "refresh-2", expires_in: 3600 }),
        { status: 200 }
      );
    }
    if (target.includes("/rest/v1/tm_machines")) {
      return new Response("[]", { status: 200, headers: { "content-type": "application/json" } });
    }
    return new Response("{}", { status: 404 });
  };

  const session = await signInSupabasePhone(
    {
      supabaseUrl: "https://abc.supabase.co",
      anonKey: "sb_publishable_test",
      email: "phone@example.com",
      password,
    },
    fetchImpl
  );
  assert.equal(session.accessToken, "access-1");
  await claimPhonePairing(
    {
      supabaseUrl: "https://abc.supabase.co",
      anonKey: "sb_publishable_test",
      accessToken: session.accessToken,
      machineId: "mach-9",
      code: "ABCD-9999",
    },
    fetchImpl
  );

  const machine = {
    id: "m-phone",
    name: "ThinkPad",
    role: "laptop",
    supabaseUrl: "https://abc.supabase.co",
    supabaseAnonKey: "sb_publishable_test",
    supabaseMachineId: "mach-9",
    supabasePhoneToken: session.accessToken,
    supabaseRefreshToken: session.refreshToken,
    supabaseTokenExpiresAt: new Date(Date.now() + 60 * 60 * 1000).toISOString(),
    tier: "offline",
    online: false,
  };
  const empty = await probeMachineTier(machine, fetchImpl);
  assert.equal(empty.online, false);
  assert.equal(empty.tier, "relay");

  const stale = {
    ...machine,
    supabaseTokenExpiresAt: new Date(Date.now() - 1000).toISOString(),
  };
  const refreshed = await ensureSupabaseSession(stale, fetchImpl);
  assert.equal(refreshed.supabasePhoneToken, "access-2");
  assert.equal(refreshed.supabaseRefreshToken, "refresh-2");
  assert.equal(JSON.stringify(refreshed).includes(password), false);

  const fresh = await ensureSupabaseSession(refreshed, fetchImpl);
  assert.equal(fresh.supabasePhoneToken, "access-2");
  assert.equal(calls.filter((call) => String(call.url).includes("grant_type=refresh_token")).length, 1);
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
  const guest = { ...oracleVm, role: "vmware", name: "Lab", id: "lab" };
  assert.equal(detectLidCloseFailover(laptop, true, [guest, oracleVm]).targetVm.id, "oci");
  assert.equal(detectLidCloseFailover(laptop, true, [guest]).targetVm.id, "lab");
  assert.equal(detectLidCloseFailover(laptop, true, [{ ...guest, online: false }]), null);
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

test("shared spoken-turn router keeps parity across web and mobile", () => {
  const cases = [
    { text: "stop", is_speaking: true, job_status: "running" },
    { text: "how's it going?", job_status: "running" },
    { text: "also skip crypto accounts", job_status: "running" },
    { text: "stop", job_status: "running" },
    { text: "yes", pending_cancel_confirm: true, job_status: "running" },
    { text: "here is my otp code", job_status: "needs_human", secret_handoff: true },
    { text: "send it now", has_open_draft: true, voice_send_enabled: false, via_push_to_talk: true, ms_since_readback: 2000 },
    { text: "send it now", has_open_draft: true, voice_send_enabled: true, via_push_to_talk: true, ms_since_readback: 2000 },
    { text: "check my inbox", wake_word: "hey taskmaster", via_push_to_talk: false },
    { text: "Hey, Taskmaster!", wake_word: "hey taskmaster", via_push_to_talk: false },
    { text: "Hey Taskmaster: how's it going?", wake_word: "hey taskmaster", via_push_to_talk: false, job_status: "running" },
    { text: "check my inbox", wake_word: "hey taskmaster", via_push_to_talk: true },
  ];
  for (const c of cases) {
    assert.deepEqual(classifySpokenTurn(c), webClassifySpokenTurn(c));
  }
  assert.equal(classifySpokenTurn(cases[0]).action, "barge_in_only");
  assert.equal(classifySpokenTurn(cases[1]).progress_only, true);
  assert.equal(classifySpokenTurn(cases[2]).action, "steer");
  assert.equal(classifySpokenTurn(cases[3]).spoken_prompt, "Stop the job, yes?");
  assert.equal(classifySpokenTurn(cases[4]).action, "cancel_confirmed");
  assert.equal(classifySpokenTurn(cases[5]).action, "block_secret");
  assert.equal(classifySpokenTurn(cases[6]).action, "tap_required_to_send");
  assert.equal(classifySpokenTurn(cases[7]).action, "send_draft_now");
  assert.equal(classifySpokenTurn(cases[8]).action, "wake_ignored");
  assert.equal(classifySpokenTurn(cases[9]).action, "wake_ack");
  assert.equal(classifySpokenTurn(cases[10]).action, "ask");
  assert.equal(classifySpokenTurn(cases[10]).progress_only, true);
  assert.equal(classifySpokenTurn(cases[11]).action, "start_task");

  assert.equal(formatVoiceStateLine("listening", false), "Voice: listening");
  assert.equal(formatVoiceStateLine("speaking", true), "Voice: speaking · cloud fallback");
  assert.deepEqual(
    splitSpeechSentences("First short clause is ready. Second sentence follows cleanly!"),
    ["First short clause is ready.", "Second sentence follows cleanly!"]
  );
  assert.deepEqual(
    mobileSplitSpeechSentences("First short clause is ready. Second sentence follows cleanly!"),
    splitSpeechSentences("First short clause is ready. Second sentence follows cleanly!")
  );
});

test("TaskmasterClient supports direct bot job routes and Supabase relay catch-up", async () => {
  const directCalls = [];
  const directClient = new TaskmasterClient(
    {
      id: "m1",
      name: "Laptop",
      role: "laptop",
      directUrl: "http://192.168.1.50:8737",
      token: "tok-1",
      tier: "direct",
      online: true,
    },
    async (url, init) => {
      directCalls.push({ url: String(url), method: init?.method, body: init?.body });
      if (String(url).endsWith("/ask")) {
        return new Response(
          JSON.stringify({ aside: { ts: 1, question: "status?", answer: "Working (5s).", source: "digest" } }),
          { status: 200 }
        );
      }
      if (String(url).endsWith("/steer")) {
        return new Response(JSON.stringify({ outcome: "queued" }), { status: 200 });
      }
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    }
  );

  const askRes = await directClient.askComputerSession("cs-1", "status?");
  assert.equal(askRes.aside.answer, "Working (5s).");
  const steerRes = await directClient.steerComputerSession("cs-1", "focus on docs");
  assert.equal(steerRes.outcome, "queued");
  assert.match(directCalls[0].url, /\/api\/computer\/sessions\/cs-1\/ask$/);
  assert.match(directCalls[1].url, /\/api\/computer\/sessions\/cs-1\/steer$/);

  const relayUrls = [];
  const relayClient = new TaskmasterClient(
    {
      id: "m2", activeProject: "/old",
      name: "Laptop",
      role: "laptop",
      supabaseUrl: "https://demo.supabase.co",
      supabaseAnonKey: "anon-key",
      supabaseMachineId: "mach-1",
      supabasePhoneToken: "jwt-1",
      tier: "relay",
      online: true,
    },
    async (url, init) => {
      const s = String(url);
      relayUrls.push({ url: s, method: init?.method, body: init?.body });
      if (s.includes("/rest/v1/tm_bot_messages")) {
        return new Response(
          JSON.stringify([{ message_key: "cs-1:reply", seq: 6, bot_id: "taskmaster-pa", session_id: "cs-1", role: "assistant", text: "Done." }]),
          { status: 200 }
        );
      }
      if (init?.method === "POST" && s.includes("/rest/v1/tm_commands")) {
        return new Response(JSON.stringify([{ id: "cmd-99" }]), { status: 201 });
      }
      if (s.includes("/rest/v1/tm_commands?id=eq.cmd-99")) {
        return new Response(
          JSON.stringify([{ status: "done", result_json: { topic: "call", publicKey: "peer", ok: true, wav_base64: "UklGRg==", cloud_fallback: true } }]),
          { status: 200 }
        );
      }
      return new Response(JSON.stringify([]), { status: 200 });
    }
  );

  const catchup = await relayClient.listBotMessages("taskmaster-pa", 5);
  assert.equal(catchup.length, 1);
  assert.equal(catchup[0].text, "Done.");
  assert.match(relayUrls[0].url, /seq=gt\.5/);

  const tts = await relayClient.synthesizeSpeech("Hello phone");
  assert.equal(tts.wavBase64, "UklGRg==");
  assert.equal(tts.cloudFallback, true);
  assert.match(String(relayUrls[1].body), /voice\.speak/);
  const offer = await relayClient.cloudVoiceOffer("ephemeral");
  const command = JSON.parse(relayUrls.find(r => r.body?.includes("voice.duplex")).body);
  assert.deepEqual(command.payload_json, { publicKey: "ephemeral" });
  assert.equal(offer.topic, "call");
  assert.equal(offer.publicKey, "peer");
  assert.equal(offer.endpoint, "wss://demo.supabase.co/realtime/v1/websocket?apikey=anon-key&vsn=1.0.0");
});

test("TaskmasterClient supports bot converse, cards, draft send, pages, tasks, and relay catch-up", async () => {
  const directUrls = [];
  const client = new TaskmasterClient(
    {
      id: "m-cards",
      name: "Laptop",
      role: "laptop",
      directUrl: "http://192.168.1.50:8737",
      token: "tok-1",
      tier: "direct",
      online: true,
    },
    async (url, init) => {
      const s = String(url);
      directUrls.push({ url: s, method: init?.method });
      if (s.endsWith("/api/bots/converse")) {
        return new Response(
          JSON.stringify({ ok: true, bot: { id: "b-watch", name: "AI Watch" }, card: { id: "c1", kind: "question", status: "open", prompt: "Frequency?", options: ["Morning"], multi: false, allow_custom: true, allow_skip: true, payload: {} } }),
          { status: 200 }
        );
      }
      if (s.includes("/cards/c1/send")) {
        assert.deepEqual(JSON.parse(init.body).reviewed_payload, { arguments: { body: "Reviewed text" } });
        return new Response(
          JSON.stringify({ ok: true, card: { id: "c1", status: "answered" }, result: { sent: true } }),
          { status: 200 }
        );
      }
      if (s.includes("/cards/c1/answer")) {
        return new Response(
          JSON.stringify({ ok: true, card: { id: "c1", status: "answered" } }),
          { status: 200 }
        );
      }
      if (s.includes("/cards")) {
        return new Response(
          JSON.stringify({ cards: [{ id: "c1", bot_id: "b-watch", kind: "draft", status: "open", prompt: "Post reply", options: ["Send", "Edit", "Discard"], multi: false, allow_custom: true, allow_skip: true, payload: {} }] }),
          { status: 200 }
        );
      }
      if (s.endsWith("/pages")) {
        return new Response(
          JSON.stringify({ pages: [{ id: "pg1", bot_id: "b-watch", title: "Brief", summary: "3 items", markdown: "Details", citations: ["https://example.com"], created_at: 1 }] }),
          { status: 200 }
        );
      }
      if (s.endsWith("/tasks")) {
        return new Response(
          JSON.stringify({ tasks: [{ id: "tk1", bot_id: "b-watch", title: "Check AI", status: "done", session_id: "s1", body: "Summary body", result_ref: "pg1", created_at: 1, updated_at: 2 }] }),
          { status: 200 }
        );
      }
      if (s.includes("/approvals/ap-1/approve")) {
        return new Response(JSON.stringify({ ok: true }), { status: 200 });
      }
      if (s.endsWith("/runs/r1/flags")) {
        return new Response(JSON.stringify({ ok: true, lastBody: JSON.parse(String(init?.body || "{}")) }), { status: 200 });
      }
      return new Response(JSON.stringify({}), { status: 200 });
    }
  );

  const conv = await client.converseBot("Watch AI news");
  assert.equal(conv.bot.id, "b-watch");
  const cards = await client.listBotCards("b-watch", "open");
  assert.equal(cards.length, 1);
  const ans = await client.answerBotCard("b-watch", "c1", { choice: ["Morning"], via: "tap" });
  assert.equal(ans.card.status, "answered");
  const sent = await client.sendBotDraftCard("b-watch", "c1", { via: "tap", reviewed_payload: { arguments: { body: "Reviewed text" } } });
  assert.equal(sent.card.status, "answered");
  const pages = await client.listBotPages("b-watch");
  assert.equal(pages[0].markdown, "Details");
  assert.deepEqual(pages[0].citations, ["https://example.com"]);
  const tasks = await client.listBotTasks("b-watch");
  assert.equal(tasks[0].status, "done");
  assert.equal(tasks[0].body, "Summary body");
  assert.equal(tasks[0].result_ref, "pg1");
  await client.decideApproval("ap-1", "allow");
  assert.ok(directUrls.some((u) => u.url.endsWith("/api/approvals/ap-1/approve")));
  await client.snoozeRun("r1", 2);
  await client.snoozeRun("r1", null);
  assert.match(directUrls[0].url, /\/api\/bots\/converse$/);

  const relayClient = new TaskmasterClient(
    {
      id: "m-relay-cards",
      name: "Laptop",
      role: "laptop",
      supabaseUrl: "https://demo.supabase.co",
      supabaseAnonKey: "anon-key",
      supabaseMachineId: "mach-1",
      supabasePhoneToken: "jwt-1",
      tier: "relay",
      online: true,
    },
    async (url) => {
      if (String(url).includes("tm_cloud_state") && String(url).includes("namespace=eq.bots")) {
        return new Response(
          JSON.stringify([{
            state_json: {
              cards: [
                { id: "rc1", bot_id: "taskmaster-pa", kind: "draft", status: "open", prompt: "Email Sam", options: ["Send"], multi: false, allow_custom: false, allow_skip: true, payload: {} },
                { id: "rc2", bot_id: "other", kind: "draft", status: "open", prompt: "Ignore", options: [], multi: false, allow_custom: false, allow_skip: false, payload: {} }
              ],
              pages: [
                { id: "rp1", bot_id: "taskmaster-pa", title: "Relay Brief", summary: "Hi", markdown: "Relay md", citations: [], created_at: 1 }
              ],
              tasks: [
                { id: "rt1", bot_id: "taskmaster-pa", title: "Relay task", status: "working", session_id: "s1", body: "step 1", created_at: 1, updated_at: 1 }
              ]
            }
          }]),
          { status: 200 }
        );
      }
      return new Response(JSON.stringify([]), { status: 200 });
    }
  );
  const relayCards = await relayClient.listBotCards("taskmaster-pa", "open");
  assert.equal(relayCards.length, 1);
  assert.equal(relayCards[0].id, "rc1");
  const relayPages = await relayClient.listBotPages("taskmaster-pa");
  assert.equal(relayPages.length, 1);
  assert.equal(relayPages[0].markdown, "Relay md");
  const relayTasks = await relayClient.listBotTasks("taskmaster-pa");
  assert.equal(relayTasks.length, 1);
  assert.equal(relayTasks[0].body, "step 1");
});

const { runAction, runStatus, inboxItems, switchRole } = await import("../src/runState.ts");
const paused = {
  id: "plan-1", active: false, phase: "building", state: "blocked", needs_you: true,
  budget_guard: { active: true, sentence: "Paused after spending $12.", spent_usd: 12, estimate_usd: 6 },
};

test("budget guard takes precedence over retry and only offers an override on a paused run", () => {
  assert.equal(runAction({ ...paused, limit: { kind: "quota" } }), "budget");
  assert.equal(runStatus(paused), "Paused after spending $12.");
  assert.equal(switchRole(paused), "worker");
  assert.equal(runAction({ ...paused, active: true }), "stop");
  assert.equal(runAction({ ...paused, active: true, cancelling: true }), null);
  assert.equal(runAction({ ...paused, phase: "awaiting_approval" }), "approve");
  for (const phase of ["done", "failed"]) assert.equal(runAction({ ...paused, phase }), null);
  assert.equal(runAction({ ...paused, budget_guard: { active: false } }), "resume");
  assert.equal(runAction({ phase: "failed", cancelled: true, active: false }), "resume");
  assert.equal(runAction({ phase: "building", pending_approvals: 1 }), null);
});

test("a provider pause keeps its reset, role and retry separate from a budget override", () => {
  const run = { ...paused, budget_guard: null, state_reason: "Quota reached.", limit: { role: "Reviewer", reset: "17:00" } };
  assert.equal(runAction(run), "retry");
  assert.equal(switchRole(run), "reviewer");
  assert.equal(runStatus(run), "Quota reached. Resets 17:00.");
  assert.equal(runStatus({ ...run, error: "Try again at 17:00." }), "Try again at 17:00.");
});

test("Inbox includes every approval and links each other blocked run once", () => {
  const approvals = [{ id: "a", run: "b" }, { id: "c", run: "b" }];
  const runs = [paused, { id: "b", needs_you: true }, { id: "d", active: true }];
  assert.deepEqual(inboxItems(runs, approvals), [
    { approval: approvals[0] }, { approval: approvals[1] }, { run: paused },
  ]);
});

const connection = {
  directUrl: "http://host.test", tier: "direct", token: "fixture", activeProject: "/work",
  supabaseUrl: "https://relay.test", supabaseMachineId: "test", supabaseAnonKey: "fixture",
};

test("resume and switch use the selected project, with an explicit override only for budget", async () => {
  const requests = [];
  const client = new TaskmasterClient(connection, async (url, init) => {
    requests.push([url, init.method, init.headers["X-Taskmaster-Project"], JSON.parse(init.body)]);
    return Response.json({ id: "a b" });
  });
  await client.switchProvider("a b", "worker", "codex");
  await client.resumeRun("a b");
  await client.resumeRun("a b", { override_budget: true });
  assert.deepEqual(requests, [
    ["http://host.test/api/runs/a%20b/roles", "POST", "/work", { roles: { worker: "codex" }, models: { worker: "" } }],
    ["http://host.test/api/runs/a%20b/resume", "POST", "/work", {}],
    ["http://host.test/api/runs/a%20b/resume", "POST", "/work", { override_budget: true }],
  ]);
});

test("a daemon conflict never replays a resume through the relay", async () => {
  let calls = 0;
  const client = new TaskmasterClient(connection, async () => {
    calls++;
    return Response.json({ error: "this run is over" }, { status: 409 });
  });
  await assert.rejects(client.resumeRun("a"), /this run is over/);
  assert.equal(calls, 1);
  assert.equal(client.transportMeta.tier, "direct");
});

test("relay resumes the guarded run by ID and failed lists do not look empty", async () => {
  let command;
  const client = new TaskmasterClient({ ...connection, tier: "relay" }, async (url, init) => {
    if (init.method === "POST") {
      command = JSON.parse(init.body);
      return Response.json([{ id: "command" }]);
    }
    if (url.includes("tm_commands?")) return Response.json([{ status: "done" }]);
    return Response.json({}, { status: 503 });
  });
  await client.resumeRun("a", { override_budget: true });
  assert.equal(command.kind, "run.resume");
  assert.deepEqual(command.payload_json, { project: "/work", run_id: "a" });
  await assert.rejects(client.listRuns(), /load runs/);
  await assert.rejects(client.listApprovals(), /load approvals/);
});

test("phone palettes keep words legible on every surface", async () => {
  const { themeForScheme } = await import("../src/theme.ts");
  const luminance = (hex) => {
    const [r, g, b] = [1, 3, 5].map((at) => {
      const n = parseInt(hex.slice(at, at + 2), 16) / 255;
      return n <= 0.04045 ? n / 12.92 : ((n + 0.055) / 1.055) ** 2.4;
    });
    return 0.05 + 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  for (const scheme of ["dark", "light"]) {
    const theme = themeForScheme(scheme);
    assert.equal(theme.mode, scheme);
    const reads = (fore, back) => {
      const ratio = luminance(theme[fore]) / luminance(theme[back]);
      assert.ok(Math.max(ratio, 1 / ratio) >= 4.5, `${scheme} ${fore} on ${back}`);
    };
    for (const fore of ["ink", "muted", "accent", "danger"]) for (const back of ["bg", "surface", "surfaceElevated"]) reads(fore, back);
    reads("accentInk", "accentBg");
    reads("ink", "accentSoft");
  }
});

test("the relay loads the selected project's full plan before approval", async () => {
  const detail = { id: "shop", plan: { pages: [{ id: "catalog", brief: "Browse books" }] } };
  const client = new TaskmasterClient({ ...connection, tier: "relay" }, async (url) => {
    const query = new URL(url).searchParams;
    assert.equal(query.get("machine_id"), "eq.test");
    assert.equal(query.get("project"), "eq.work");
    assert.equal(query.get("select"), "detail_json");
    return Response.json([{ detail_json: detail }]);
  });
  assert.deepEqual(await client.getRun("shop"), detail);
  await assert.rejects(client.getRun("other"), /haven’t synced/);
});

test("native streaming keeps project and authorization in headers and joins split frames", async () => {
  const chunks = ["event: agent\r\ndata: {\"kind\":\"note\"", "}\r\n\r", "\nevent: idle\ndata: {\"phase\":\"done\"}\n\n"];
  const client = new TaskmasterClient(connection, assert.fail, async (url, init) => {
    const params = new URL(url).searchParams;
    assert.equal(params.has("token"), false);
    assert.equal(params.has("project"), false);
    assert.equal(params.get("agents_after"), "12");
    assert.equal(init.headers["X-Taskmaster-Project"], "/work");
    assert.equal(init.headers.Authorization, "Bearer " + connection.token);
    return new Response(new ReadableStream({
      start(controller) {
        for (const chunk of chunks) controller.enqueue(new TextEncoder().encode(chunk));
        controller.close();
      },
    }));
  });
  const agents = [];
  const phase = await new Promise((resolve, reject) => {
    client.subscribeRunStream("story", {
      onAgent: (entry) => agents.push(entry), onIdle: resolve, onError: reject,
    }, { agentsAfter: 12 });
  });
  assert.equal(phase, "done");
  assert.deepEqual(agents, [{ kind: "note" }]);
});

test("Inbox uses one feed for all bots and keeps closed cards out of relay decisions", async () => {
  const cards = [{ id: "q", bot_id: "scout", status: "open" }, { id: "d", bot_id: "editor", status: "answered" }];
  const scan = { id: "scan", bot_id: "scout", routine_id: "daily", ended_at: 42, outcome: "silent", scanned: 10, new_items: 2 };
  const watch_runs = [{ ...scan, sources: ["private source"], error: "private details" }];
  const direct = new TaskmasterClient(connection, async url => {
    assert.equal(String(url), "http://host.test/api/inbox/bots?offset=80");
    return Response.json({ cards: [], bots: [], open_count: 80, watch_runs: [] });
  });
  assert.equal((await direct.botInbox(80)).open_count, 80);
  const relay = new TaskmasterClient({ ...connection, tier: "relay" }, async url => {
    assert.match(String(url), /namespace=eq.bots/);
    return Response.json([{ state_json: { cards, watch_runs, open_count: 85 } }]);
  });
  const feed = await relay.botInbox();
  assert.deepEqual(feed.cards, [cards[0]]);
  assert.equal(feed.open_count, 85);
  assert.deepEqual(feed.watch_runs, [scan]);
  const legacy = new TaskmasterClient(connection, async () =>
    Response.json({ cards: [], bots: [], open_count: 0, watch_runs }));
  assert.deepEqual((await legacy.botInbox()).watch_runs, [scan]);
});

test("bot connectors expose only granted statuses on direct and relay connections", async () => {
  const data = {
    bots: [{ id: "writer", custom_mcps: ["Mail"] }, { id: "none" }, { id: "all", custom_mcps: ["*"] }],
    connectors: [{ name: "mail", health: "needs sign-in", url: "unused" }, { name: "news", health: "connected" }],
  };
  for (const relay of [false, true]) {
    const client = new TaskmasterClient(relay ? { ...connection, tier: "relay" } : connection, async url => {
      assert.match(String(url), relay ? /namespace=eq.bots/ : /api\/bots\?connectors=1/);
      return Response.json(relay ? [{ state_json: data }] : data);
    });
    const [writer, none, all] = await client.listBots();
    assert.deepEqual(writer.connectors, [{ name: "mail", health: "needs sign-in" }]);
    assert.deepEqual(none.connectors, []);
    assert.equal(all.connectors.length, 2);
  }
});

test("mobile routine management strips private feed URLs and supports direct and relay controls", async () => {
  const legacyRoutine = {
    id: "rt-news",
    name: "Tech news",
    kind: "feed",
    schedule: "0 * * * *",
    bot_id: "scout",
    enabled: true,
    run_count: 4,
    last_status: "silent",
    webhook_token: "wh-secret",
    watch: {
      sources: [{ kind: "rss", url: "https://private.example/secret.xml" }],
      output: "draft",
      digest_times: ["09:00"],
      quiet_hours: "22:00-07:00",
      backoff: { failures: 5, paused_reason: "internal error" },
    },
  };
  const directCalls = [];
  const direct = new TaskmasterClient(connection, async (url, init) => {
    directCalls.push({ url: String(url), method: init?.method, body: init?.body });
    if (String(url).endsWith("/api/computer/routines") && (!init?.method || init.method === "GET")) {
      return Response.json({ routines: [legacyRoutine] });
    }
    return Response.json({ ok: true });
  });
  const list = await direct.listRoutines("scout");
  assert.equal(list.length, 1);
  assert.equal(JSON.stringify(list).includes("secret.xml"), false);
  assert.equal(JSON.stringify(list).includes("wh-secret"), false);
  assert.equal(list[0].watch_summary?.source_count, 1);
  assert.equal(list[0].watch_summary?.paused, true);
  await direct.toggleRoutine("rt-news", false);
  await direct.runRoutine("rt-news");
  await direct.createFeedWatch({
    bot_id: "scout",
    name: "Releases",
    schedule: "hourly",
    prompt: "Draft release summaries",
    urls: ["https://news.example/rss"],
  });
  assert.ok(directCalls.some((c) => c.url.endsWith("/api/computer/routines/rt-news/toggle")));
  assert.ok(directCalls.some((c) => c.url.endsWith("/api/computer/routines/rt-news/run")));
  assert.ok(directCalls.some((c) => c.url.endsWith("/api/computer/routines") && c.method === "POST"));

  const relay = new TaskmasterClient({ ...connection, tier: "relay" }, async (url) => {
    if (String(url).includes("namespace=eq.routines")) {
      return Response.json([{ state_json: { computer: { routines: [legacyRoutine] } } }]);
    }
    return Response.json({ ok: true });
  });
  const relayList = await relay.listRoutines("scout");
  assert.equal(relayList.length, 1);
  assert.equal(JSON.stringify(relayList).includes("secret.xml"), false);
});

test("relay lists and approvals scope to activeProject, archived/snoozed runs stay out of Inbox, and progress keys dedupe", async () => {
  const { inboxItems, isArchived, isSnoozed, runProgressKey } = await import("../src/runState.ts");
  const seenUrls = [];
  const relay = new TaskmasterClient(
    { ...connection, tier: "relay", activeProject: "/home/naren/Documents/AppTwo" },
    async (url) => {
      seenUrls.push(String(url));
      if (String(url).includes("/rest/v1/tm_runs")) {
        return Response.json([{ summary_json: { id: "r-two", phase: "working", active: true } }]);
      }
      if (String(url).includes("/rest/v1/tm_interactions")) {
        return Response.json([
          { payload_json: { id: "ap-one", run: "r-one", tool: "shell", project: "/home/naren/Documents/AppOne" } },
          { payload_json: { id: "ap-two", run: "r-two", tool: "shell", project: "/home/naren/Documents/AppTwo" } },
        ]);
      }
      if (String(url).includes("namespace=eq.computer_settings")) {
        return Response.json([{ state_json: { settings: { voice_wake_word: "hey taskmaster", voice_send_enabled: true } } }]);
      }
      return Response.json([]);
    }
  );
  const runs = await relay.listRuns();
  assert.equal(runs.length, 1);
  assert.match(seenUrls.find((u) => !u.endsWith("/api/health")), /project=eq\.AppTwo/);
  const approvals = await relay.listApprovals();
  assert.deepEqual(approvals.map((a) => a.id), ["ap-two"]);
  const settings = await relay.getComputerSettings();
  assert.equal(settings.voice_wake_word, "hey taskmaster");
  assert.equal(settings.voice_send_enabled, true);

  const now = Date.parse("2026-12-13T12:00:00Z");
  const archived = { id: "r-arch", phase: "awaiting_approval", needs_you: true, flags: { archived: true } };
  const snoozed = { id: "r-snz", phase: "awaiting_approval", needs_you: true, flags: { snoozed_until: "2026-12-13T13:00:00Z" } };
  const woken = { id: "r-woke", phase: "awaiting_approval", needs_you: true, flags: { snoozed_until: "2026-12-13T11:00:00Z" } };
  assert.equal(isArchived(archived), true);
  assert.equal(isSnoozed(snoozed, now), true);
  assert.equal(isSnoozed(woken, now), false);
  const items = inboxItems([archived, snoozed, woken], [], now);
  assert.deepEqual(items.map((d) => ("run" in d ? d.run.id : d.approval.id)), ["r-woke"]);

  const r1 = { id: "r-1", phase: "working", active: true, pages: [{ state: "passed" }, { state: "pending" }], spent: { cost_usd: 0.42 } };
  assert.equal(runProgressKey(r1), runProgressKey({ ...r1 }));
  assert.notEqual(runProgressKey(r1), runProgressKey({ ...r1, spent: { cost_usd: 0.50 } }));
});

test("TaskmasterClient exposes Computer and Chrome Extension status, pause, and live tab capture over direct and relay", async () => {
  const directSeen = [];
  const direct = new TaskmasterClient(
    {
      id: "m-comp-direct",
      name: "Laptop",
      role: "laptop",
      directUrl: "http://127.0.0.1:4310",
      token: "tok-comp",
      tier: "direct",
      online: true,
    },
    async (url, init) => {
      const s = String(url);
      directSeen.push({ url: s, method: init?.method || "GET", body: init?.body ? JSON.parse(String(init.body)) : null });
      if (s.endsWith("/api/computer/status")) {
        return Response.json({ enabled: true, bot_desktop: true, mode: "host", chrome_extension_connected: true, chrome_extension_tabs: 3 });
      }
      if (s.endsWith("/api/extension/status")) {
        return Response.json({ status: { connected: true, enabled: true, paused: false, tab_count: 3 } });
      }
      if (s.endsWith("/api/extension/config")) {
        return Response.json({ ok: true });
      }
      if (s.endsWith("/api/extension/screen?fresh=1")) {
        return Response.json({ ok: true, frame: { mime: "image/jpeg", data_base64: "abc123", url: "https://example.com", title: "Example" } });
      }
      return Response.json({ ok: true });
    }
  );

  const st = await direct.getComputerStatus();
  assert.equal(st.enabled, true);
  assert.equal(st.chrome_extension_connected, true);
  assert.equal(st.chrome_extension_tabs, 3);

  await direct.setExtensionPaused(true);
  assert.deepEqual(directSeen.find((r) => r.url.endsWith("/api/extension/config"))?.body, { paused: true });

  const shot = await direct.captureComputerScreen("chrome");
  assert.equal(shot.source, "chrome");
  assert.equal(shot.data, "abc123");
  assert.equal(shot.url, "https://example.com");

  const relayCommands = [];
  const relay = new TaskmasterClient(
    {
      id: "m-comp-relay",
      name: "Laptop",
      role: "laptop",
      supabaseUrl: "https://demo.supabase.co",
      supabaseAnonKey: "anon",
      supabaseMachineId: "mach-comp",
      supabasePhoneToken: "jwt",
      tier: "relay",
      online: true,
    },
    async (url, init) => {
      const s = String(url);
      if (s.includes("namespace=eq.computer_status")) {
        return Response.json([
          {
            state_json: {
              capabilities: { enabled: true, bot_desktop: true, mode: "host" },
              chrome_extension: { connected: true, enabled: true, paused: true, tab_count: 5 },
            },
          },
        ]);
      }
      if (s.includes("/rest/v1/tm_commands") && init?.method === "POST") {
        const body = JSON.parse(String(init.body));
        relayCommands.push(body);
        return Response.json([{ id: "cmd-ext-1" }]);
      }
      if (s.includes("/rest/v1/tm_commands?id=eq.cmd-ext-1")) {
        return Response.json([
          {
            id: "cmd-ext-1",
            status: "done",
            result_json: { source: "chrome", mime: "image/jpeg", data: "relayjpg", url: "https://mail.google.com", title: "Inbox" },
          },
        ]);
      }
      return Response.json([]);
    }
  );

  const relayStatus = await relay.getComputerStatus();
  assert.equal(relayStatus.chrome_extension_connected, true);
  assert.equal(relayStatus.chrome_extension_paused, true);
  assert.equal(relayStatus.chrome_extension_tabs, 5);

  const relayShot = await relay.captureComputerScreen("chrome");
  assert.equal(relayShot.source, "chrome");
  assert.equal(relayShot.data, "relayjpg");
  assert.equal(relayCommands[0].kind, "computer.screen");
  assert.deepEqual(relayCommands[0].payload_json, { source: "chrome" });
});

test("computer status normalizes complete capabilities across direct, snapshot and live with Chrome flag precedence", async () => {
  const capabilities = {
    enabled: true,
    bot_desktop: false,
    mode: "host",
    display_scale: 1.5,
    virtual_desktop: {
      available: true,
      xvfb_installed: true,
      wm: "openbox",
      running: false,
      display: null,
      width: 1920,
      height: 1080,
      install_hint: "sudo apt install -y xvfb openbox",
    },
    display: ":0",
    wayland: "wayland-0",
    wayland_remote_connected: true,
    screenshot_backend: "grim",
    pointer_backend: "wayland-portal",
    keyboard_backend: "wayland-portal",
    window_backend: "wayland-atspi",
    clipboard_backend: "wl-clipboard",
    install_hint: "Allow remote desktop permission",
    chrome_extension_connected: false,
    chrome_extension_paused: false,
    chrome_extension_tabs: 0,
    dexter: {
      installed: true,
      running: false,
      server_url: "http://127.0.0.1:8080",
      model: "dexter-1",
      install_dir: "/tmp/dexter",
    },
  };
  const extension = {
    connected: true,
    enabled: true,
    paused: true,
    browser_name: "Chrome",
    tab_count: 4,
    active_tab_id: 9,
    tabs: [{ id: 1, title: "Mail", url: "https://mail.example", active: true }],
  };
  const relayMachine = {
    id: "m-status",
    name: "Laptop",
    role: "laptop",
    supabaseUrl: "https://demo.supabase.co",
    supabaseAnonKey: "anon",
    supabaseMachineId: "mach-status",
    supabasePhoneToken: "jwt",
    tier: "relay",
    online: true,
  };
  const direct = new TaskmasterClient(
    {
      id: "m-status-direct",
      name: "Laptop",
      role: "laptop",
      directUrl: "http://127.0.0.1:4310",
      token: "tok-status",
      tier: "direct",
      online: true,
    },
    async (url) => {
      const s = String(url);
      if (s.endsWith("/api/computer/status")) return Response.json(capabilities);
      if (s.endsWith("/api/extension/status")) return Response.json({ status: extension });
      return Response.json({ error: "unexpected" }, { status: 404 });
    }
  );
  const snapshot = new TaskmasterClient(relayMachine, async (url) => {
    assert.match(String(url), /namespace=eq\.computer_status/);
    return Response.json([
      { state_json: { capabilities, chrome_extension: extension } },
    ]);
  });
  const commands = [];
  const live = new TaskmasterClient(relayMachine, async (url, init) => {
    const s = String(url);
    if (s.includes("/rest/v1/tm_commands") && init?.method === "POST") {
      const body = JSON.parse(String(init.body));
      commands.push(body);
      return Response.json([{ id: "status-cmd-1" }]);
    }
    if (s.includes("/rest/v1/tm_commands?id=eq.status-cmd-1")) {
      return Response.json([
        {
          status: "done",
          result_json: { ok: true, capabilities, chrome_extension: extension },
        },
      ]);
    }
    return Response.json([]);
  });

  const [directStatus, snapshotStatus, liveStatus] = await Promise.all([
    direct.getComputerStatus(),
    snapshot.getComputerStatus(),
    live.getComputerStatus(),
  ]);
  assert.equal(commands[0].kind, "computer.status");
  assert.deepEqual(snapshotStatus, directStatus);
  assert.deepEqual(liveStatus, directStatus);
  assert.equal(directStatus.bot_desktop, false);
  assert.equal(directStatus.display_scale, 1.5);
  assert.equal(directStatus.display, ":0");
  assert.equal(directStatus.wayland, "wayland-0");
  assert.equal(directStatus.wayland_remote_connected, true);
  assert.equal(directStatus.keyboard_backend, "wayland-portal");
  assert.equal(directStatus.clipboard_backend, "wl-clipboard");
  assert.equal(directStatus.virtual_desktop?.available, true);
  assert.equal(directStatus.virtual_desktop?.install_hint, "sudo apt install -y xvfb openbox");
  assert.equal(directStatus.install_hint, "Allow remote desktop permission");
  assert.equal(directStatus.chrome_extension_connected, true);
  assert.equal(directStatus.chrome_extension_paused, true);
  assert.equal(directStatus.chrome_extension_tabs, 4);
  assert.deepEqual(directStatus.chrome_extension, extension);

  const fallback = new TaskmasterClient(
    {
      id: "m-status-fallback",
      name: "Laptop",
      role: "laptop",
      directUrl: "http://127.0.0.1:4310",
      token: "tok-status",
      tier: "direct",
      online: true,
    },
    async (url) => {
      if (String(url).endsWith("/api/computer/status")) {
        return Response.json({
          ...capabilities,
          virtual_desktop: null,
          chrome_extension_connected: true,
          chrome_extension_paused: false,
          chrome_extension_tabs: 2,
        });
      }
      return Response.json({ error: "unavailable" }, { status: 503 });
    }
  );
  const fallbackStatus = await fallback.getComputerStatus();
  assert.equal(fallbackStatus.chrome_extension, null);
  assert.equal(fallbackStatus.chrome_extension_connected, true);
  assert.equal(fallbackStatus.chrome_extension_paused, false);
  assert.equal(fallbackStatus.chrome_extension_tabs, 2);
  assert.equal(fallbackStatus.virtual_desktop?.available, false);
  assert.equal(fallbackStatus.virtual_desktop?.install_hint, null);
});

test("desktop screen preview passes since_hash, returns hash, and omits frame data when unchanged over direct and relay", async () => {
  const directBodies = [];
  const direct = new TaskmasterClient(
    {
      id: "m-screen-direct",
      name: "Laptop",
      role: "laptop",
      directUrl: "http://127.0.0.1:4310",
      token: "tok-screen",
      tier: "direct",
      online: true,
    },
    async (url, init) => {
      const s = String(url);
      if (s.endsWith("/api/computer/screen")) {
        const body = JSON.parse(String(init?.body));
        directBodies.push(body);
        if (body.since_hash === "hash-2") {
          return Response.json({ mime: "image/jpeg", hash: "hash-2", unchanged: true });
        }
        return Response.json({ mime: "image/jpeg", data: "fresh-frame", hash: "hash-2", unchanged: false });
      }
      return Response.json({ error: "unexpected request" }, { status: 404 });
    }
  );

  const first = await direct.captureComputerScreen("desktop");
  assert.equal(first.direct, true);
  assert.equal(first.hash, "hash-2");
  assert.equal(first.data, "fresh-frame");
  assert.equal(first.unchanged, false);
  assert.deepEqual(directBodies[0], { compact: true });

  const unchanged = await direct.captureComputerScreen("desktop", "hash-2");
  assert.equal(unchanged.hash, "hash-2");
  assert.equal(unchanged.data, null);
  assert.equal(unchanged.unchanged, true);
  assert.deepEqual(directBodies[1], { compact: true, since_hash: "hash-2" });

  const relayCommands = [];
  const relayResults = new Map();
  const relay = new TaskmasterClient(
    {
      id: "m-screen-relay",
      name: "Laptop",
      role: "laptop",
      supabaseUrl: "https://demo.supabase.co",
      supabaseAnonKey: "anon",
      supabaseMachineId: "mach-screen",
      supabasePhoneToken: "jwt",
      tier: "relay",
      online: true,
    },
    async (url, init) => {
      const s = String(url);
      if (s.includes("/rest/v1/tm_commands") && init?.method === "POST") {
        const body = JSON.parse(String(init.body));
        assert.equal(body.kind, "computer.screen");
        relayCommands.push(body);
        const id = "screen-cmd-" + relayCommands.length;
        relayResults.set(
          id,
          body.payload_json.since_hash === "hash-2"
            ? { source: "desktop", mime: "image/jpeg", hash: "hash-2", unchanged: true }
            : { source: "desktop", mime: "image/jpeg", data: "relay-frame", hash: "hash-2", unchanged: false }
        );
        return Response.json([{ id }]);
      }
      if (s.includes("/rest/v1/tm_commands?id=eq.screen-cmd-")) {
        const id = new URL(s).searchParams.get("id").replace(/^eq\./, "");
        return Response.json([{ status: "done", result_json: relayResults.get(id) }]);
      }
      return Response.json([]);
    }
  );

  const relayUnchanged = await relay.captureComputerScreen("desktop", "hash-2");
  assert.equal(relayUnchanged.source, "desktop");
  assert.equal(relayUnchanged.hash, "hash-2");
  assert.equal(relayUnchanged.data, null);
  assert.equal(relayUnchanged.unchanged, true);
  assert.deepEqual(relayCommands[0].payload_json, { source: "desktop", since_hash: "hash-2" });
});

test("T3 sign-in backs off on a stalled relay without delaying the first check", async (t) => {
  let now = 0;
  t.mock.method(Date, "now", () => now);
  t.mock.method(globalThis, "setTimeout", (resolve, delay) => {
    if (delay > 2000) return; // Ignore the separate fetch watchdog.
    now += delay;
    resolve();
  });
  for (const timeout of [30000, 45000]) {
    now = 0;
    const checks = [];
    const client = new TaskmasterClient({ ...connection, tier: "relay" }, async (_, init) => {
      if (init.method === "POST") return Response.json([{ id: "command" }]);
      checks.push(now);
      return Response.json([{ status: "pending" }]);
    });
    await assert.rejects(timeout === 30000 ? client.startT3Login("https://phone.test")
      : client.finishT3Login({ state: "example", code: "once", iss: null }), /did not acknowledge/);
    assert.equal(checks[0], 450);
    assert.equal(now, timeout);
    assert.ok(checks.length <= (timeout === 30000 ? 17 : 24));
  }
});

test("a lost T3 response never queues the coding prompt on another transport", async () => {
  const calls = [];
  const client = new TaskmasterClient(connection, async url => {
    calls.push(url);
    throw new Error("dropped after dispatch");
  });
  await assert.rejects(client.promptT3Code({ goal: "Review the fixture" }), /Delivery unconfirmed/);
  assert.deepEqual(calls, ["http://host.test/api/t3-code/prompt"]);
});

import { phoneCommand } from "../src/voice/assistant.ts";
test("Pixel clock commands distinguish midnight, noon, timers and ambiguous times", () => {
  assert.deepEqual(phoneCommand("Set an alarm for 12:30 a.m."), { kind: "alarm", hour: 0, minute: 30 });
  assert.deepEqual(phoneCommand("Alarm at 12 pm"), { kind: "alarm", hour: 12, minute: 0 });
  assert.deepEqual(phoneCommand("Start a 5 minute timer"), { kind: "timer", seconds: 300 });
  for (const text of ["Alarm at 7", "Alarm at 27:20", "Timer for 0 minutes", "Remind me tomorrow"]) {
    assert.equal(phoneCommand(text).kind, "clarify");
  }
  assert.equal(phoneCommand("Explain how an alarm works"), undefined);
});
test("Phone reminders use local time and preserve the label", () => {
  const now = new Date(2026, 4, 3, 18);
  assert.deepEqual(phoneCommand("Remind me to call Ana at 9 am", now), {
    kind: "reminder", label: "call Ana", at: new Date(2026, 4, 4, 9).getTime(),
  });
  assert.deepEqual(phoneCommand("Remind me in 10 minutes to take a break", now), {
    kind: "reminder", label: "take a break", at: now.getTime() + 600000,
  });
});
test("tomorrow always advances the local calendar date", () => {
  const now = new Date(2026, 11, 31, 8);
  assert.deepEqual(phoneCommand("Remind me tomorrow at 10 am to call Sam", now), {
    kind: "reminder", at: new Date(2027, 0, 1, 10).getTime(), label: "call Sam",
  });
});

test("spoken questions use read-only conversation on direct and paired relay transports", async () => {
  const reply = { answer: "The tests passed.", model: "local" };
  for (const tier of ["direct", "relay"]) {
    const client = new TaskmasterClient(tier === "relay" ? { ...connection, tier } : connection, async (url, init) => {
      if (init.method !== "POST") return Response.json([{ status: "done", result_json: reply }]);
      const data = JSON.parse(init.body);
      if (tier === "relay") {
        assert.equal(data.kind, "voice.conversation");
        assert.equal(data.payload_json.context, "tests passed");
        return Response.json([{ id: "voice" }]);
      }
      assert.equal(url, "http://host.test/api/voice/conversation");
      assert.deepEqual(data, { text: "How did it go?", context: "tests passed" });
      return Response.json(reply);
    });
    assert.deepEqual(await client.conversation("How did it go?", "tests passed"), reply);
  }
});

test("voice calls require a paired direct endpoint and keep tokens out of the URL", () => {
  for (const machine of [connection, { ...connection, tier: "relay" }, { ...connection, token: "" }]) {
    assert.throws(() => new TaskmasterClient(machine).duplexEndpoint());
  }
  for (const url of ["https://host.test", "http://127.0.0.1:8737"]) {
    assert.deepEqual(new TaskmasterClient({ ...connection, directUrl: url }).duplexEndpoint(), {
      url: url + "/api/voice/duplex", authorization: "Bearer fixture",
    });
  }
});

test("scanner accepts one-time desktop offers and rejects unrelated or reusable credentials", () => {
  assert.equal(scanOffer("https://desk.example/pair#code=A123").directUrl, "https://desk.example");
  assert.equal(scanOffer("https://desk.example/#code=A123"), null);
  assert.equal(scanOffer("https://desk.example/pair#code=A123&token=secret"), null);
  assert.equal(scanOffer("taskmaster://pair#pair=broken"), null);
  const payload = { v: 1, url: "https://abc.supabase.co", anonKey: "key", machineId: "desk",
    email: "phone@example.com", password: "test", code: "A123" };
  const qr = "https://phone.example/#pair=" + Buffer.from(JSON.stringify(payload)).toString("base64url");
  assert.equal(scanOffer(qr).supabaseMachineId, "desk");
  assert.equal(scanOffer(qr).directUrl, undefined);
});

test("cloud conversations open on the newest 200 messages in reading order", async () => {
  const client = new TaskmasterClient({
    id: "paired", role: "laptop", tier: "relay", online: true,
    supabaseUrl: "https://demo.supabase.co", supabaseMachineId: "desk",
    supabaseAnonKey: "anon", supabasePhoneToken: "phone",
  }, async url => {
    const query = new URL(url).searchParams;
    const rows = Array.from({ length: 250 }, (_, i) => ({ seq: i + 1 }));
    if (query.get("order") === "seq.desc") rows.reverse();
    return Response.json(rows.slice(0, Number(query.get("limit"))));
  });
  const rows = await client.listBotMessages("bot");
  assert.equal(rows.length, 200);
  assert.equal(rows[0].seq, 51);
  assert.equal(rows.at(-1).seq, 250);
});

test("directory matches web activity priority and orders finished runs by time", async () => {
  const { botActivity } = await import("../src/store/botActivity.ts");
  const activity = botActivity([
    { bot_id: "a", status: "done", created_at: 40 },
    { bot_id: "a", status: "needs_human", created_at: 10 },
    { bot_id: "a", status: "running", created_at: 30 },
    { status: "done", created_at: 1 },
    { status: "done", created_at: 3 },
    { status: "done", created_at: 2 },
  ]);
  assert.equal(activity.get("a").status, "needs_human");
  assert.equal(activity.get("taskmaster-pa").created_at, 3);
});

test("one QR keeps direct HTTPS and relay authorizations separate", () => {
  const payload = { v: 1, url: "https://abc.supabase.co", anonKey: "key", machineId: "desk",
    email: "phone@example.com", password: "test", code: "cloud-claim" };
  const qr = "taskmaster://pair#pair=" + Buffer.from(JSON.stringify(payload)).toString("base64url");
  const both = scanOffer(qr + "&https=https%3A%2F%2Flaptop.example&device=direct-claim");
  assert.deepEqual(both.alternate, { url: "https://laptop.example", code: "direct-claim" });
  assert.equal(both.code, "cloud-claim");
  assert.equal(scanOffer(qr + "&https=http://desk&device=direct-claim").alternate, undefined);
  assert.equal(scanOffer(qr + "&https=https://desk&device=cloud-claim").alternate, undefined);
});

test("overlapping T3 checks share tool discovery and later checks see disconnection", async () => {
  let probes = 0;
  const client = new TaskmasterClient({
    id: "laptop", name: "Laptop", role: "laptop", tier: "direct", online: true,
    directUrl: "https://laptop.example", token: "test"
  }, async url => {
    assert.match(String(url), /\/api\/t3-code\/status$/);
    const connected = ++probes === 1;
    return Response.json({t3_code:{mcp_reachable:connected, discovered_tools:connected ? ["threads"] : []}});
  });
  const [a,b] = await Promise.all([client.getT3CodeStatus(), client.getT3CodeStatus()]);
  assert.equal(probes,1);
  assert.equal(a.mcp_reachable,true);
  assert.deepEqual(a,b);
  assert.equal((await client.getT3CodeStatus()).mcp_reachable,false);
  assert.equal(probes,2);
});

import { LISTED, phoneSessions } from "../src/phoneSessions.ts";
import { chatOf } from "../src/handoff.ts";
import { VoiceTasks, taskReport } from "../src/voice/tasks.ts";

test("spoken requests need a fresh confirmation and dispatch exactly once", async () => {
  const work = new VoiceTasks();
  const sent = [];
  const client = {
    listBots: async () => [{id:"scout", name:"Scout"}, {id:"taskmaster-pa",name:"Taskmaster"}],
    startComputerSession: async input => {
      sent.push(input);
      return {id:"voice-1",status:"running",...input};
    },
  };
  assert.match(await work.turn(client,"Ask Scout to check the docs"),/Send to Scout/);
  await work.turn(client,"discard");
  await work.turn(client,"yes");
  await work.turn(client,"review my changes");
  work.pending.expires = 0;
  await work.turn(client,"confirm");
  assert.equal(sent.length,0);
  await work.turn(client,"Please ask Scout to check the docs.");
  const [first, duplicate] = await Promise.all([work.turn(client,"confirm"),work.turn(client,"yes")]);
  assert.match(first,/started/);
  assert.match(duplicate,/haven't sent/);
  assert.equal(sent.length,1);
  assert.equal(sent[0].bot_id,"scout");
  assert.equal(sent[0].task,"check the docs");
  assert.match(await work.turn(client,"cancel the task"),/Cancel/);
  await work.turn(client,"discard");
  assert.equal(sent.length,1);
});

test("voice tracks actual results, handoffs, failures and contextual follow-ups", async () => {
  const work = new VoiceTasks();
  const session = {id:"a",task:"review changes",status:"running",bot_id:"dev",bot_name:"Dev"};
  work.session = session;
  let sent;
  const client = {
    getComputerSession: async () => ({...session,status:"needs_human",handoff:{id:"review",reason:"Review access"}}),
    startComputerSession: async input => {sent=input; return {...session,id:"b",status:"running"};},
  };
  assert.match(await work.poll(client),/Needs your input. Review access/);
  assert.match(await work.turn(client,"follow up with run tests"),/Needs your input/);
  assert.equal(work.pending,undefined);
  client.getComputerSession=async()=>({...session,status:"done",final_reply:"Found a typo."});
  assert.match(await work.turn(client,"is it done?"),/Found a typo/);
  await work.turn(client,"Follow up with run tests");
  await work.turn(client,"confirm");
  assert.deepEqual(sent,{task:"run tests",bot_id:"dev",parent_session_id:"a"});
  assert.match(taskReport({...session,status:"failed",error:"No network"}),/Task failed. No network/);
});

test("loose talk while a bot works goes to its work, and never starts another", async () => {
  const said = [];
  const client = {
    talkComputerSession: async (id, text) => { said.push([id, text]); return { kind: "talk", say: "Halfway there." }; },
    listBots: async () => [{ id: "scout", name: "Scout" }],
    startComputerSession: async () => { throw Error("must not start"); },
  };
  const work = new VoiceTasks({ id: "scout", name: "Scout" }, { id: "s1", status: "running", task: "Read" });
  assert.equal(await work.turn(client, "Which page are you on?"), "Halfway there.");
  assert.deepEqual(said, [["s1", "Which page are you on"]]);
  assert.match(await work.turn(client, "my password is hunter2"), /credentials/);
  assert.equal(said.length, 1);
  assert.match(await work.turn(client, "cancel the task"), /Cancel Read/);
  assert.equal(said.length, 1);
  // An older computer cannot do this. Plain talk is then left to the conversation.
  client.talkComputerSession = async () => { throw Error("unknown remote command: computer.talk"); };
  assert.equal(await work.turn(client, "Nice weather"), undefined);
  // With nothing running, a request goes to the bot Talk was opened for, after a confirmation.
  const idle = new VoiceTasks({ id: "scout", name: "Scout" });
  assert.match(await idle.turn(client, "Find a hotel"), /^Send to Scout\. Find a hotel\?/);
});

test("the page gets the newest turns, all that still run, and none of the heavy parts", () => {
  const all = Array.from({ length: LISTED + 50 }, (_, i) => ({ id: "s" + i, status: "done", task: "t", created_at: i, steps: ["heavy"] }));
  all[0].status = "running";
  all[1].status = "needs_human";
  all.push({ id: "tick", status: "done", origin: "checkin", created_at: 1e9 });
  const got = phoneSessions(all);
  assert.equal(got.length, LISTED + 2);
  assert.equal(got[0].id, "s" + (LISTED + 49));
  assert.deepEqual(got.slice(-2).map((s) => s.id), ["s1", "s0"]);
  assert.ok(got.every((s) => !("steps" in s)));
});

test("an ambiguous direct voice start never replays via the cloud", async () => {
  let count = 0;
  const client = new TaskmasterClient({
    id:"m",name:"Laptop",role:"laptop",tier:"direct",online:true,directUrl:"https://laptop.test",token:"test",
    supabaseUrl:"https://test.supabase.co",supabaseAnonKey:"key",supabaseMachineId:"m",supabasePhoneToken:"token"
  }, async () => {count++; throw Error("Response dropped");});
  const work = new VoiceTasks();
  work.pending={kind:"start",name:"Scout",task:"review docs",bot:"scout",expires:Date.now()+5000};
  assert.match(await work.turn(client,"confirm"),/Check History/);
  assert.match(await work.turn(client,"confirm"),/No pending/);
  assert.equal(count,1);
});

test("spoken numbers work for common phone commands", () => {
  assert.deepEqual(phoneCommand("Can you start a five minute timer?"),{kind:"timer",seconds:300});
  assert.deepEqual(phoneCommand("Please set an alarm for seven AM"),{kind:"alarm",hour:7,minute:0});
});

test("desktop stream joins split frames, skips unchanged data and stops on close", async () => {
  let signal;
  const input = '{"mime":"image/jpeg","data":"A"}\n{"unchanged":true}\n{"mime":"image/jpeg","data":"B"}\n';
  const client = new TaskmasterClient(connection, assert.fail, async (url, init) => {
    assert.equal(new URL(url).pathname, "/api/computer/screen/stream");
    assert.equal(init.headers.Authorization, "Bearer " + connection.token);
    assert.equal(init.headers["X-Taskmaster-Project"], "/work");
    signal = init.signal;
    return new Response(new ReadableStream({ start(controller) {
      for (const chunk of [input.slice(0,18),input.slice(18)]) controller.enqueue(new TextEncoder().encode(chunk));
      controller.close();
    }}));
  });
  const frames = [];
  await new Promise((resolve,reject) => {
    const sub = client.subscribeDesktop(frame => {
      frames.push(frame.data);
      if (frames.length === 2) { sub.close(); resolve(); }
    }, () => reject(Error("Unexpected disconnect")));
  });
  assert.deepEqual(frames, ["A","B"]);
  assert.equal(signal.aborted, true);
});

test("an unsupported desktop stream stops without trying the relay", async () => {
  let requests = 0;
  const client = new TaskmasterClient(connection, assert.fail, async () => {
    requests++;
    return new Response(null,{status:404});
  });
  await new Promise(resolve => client.subscribeDesktop(assert.fail, resolve));
  assert.equal(requests, 1);
});

test("phone typing stays direct and never retries through the relay", async () => {
  const client = new TaskmasterClient({...connection, tier:"relay"}, assert.fail);
  await assert.rejects(client.typeDuringHandoff("job","ho","id","hello"), /direct connection/);
  const direct = new TaskmasterClient(connection, async (url, init) => {
    assert.equal(new URL(url).pathname, "/api/computer/act");
    const body = JSON.parse(init.body);
    assert.equal(body.control, "type");
    assert.equal(body.handoff_id, "ho");
    assert.equal(body.text, "hello");
    return Response.json({ok:true});
  });
  await direct.typeDuringHandoff("job","ho","id","hello");
});

import { desktopPoint } from "../src/desktopPreview.ts";

test("desktop clicks respect wide and tall image bounds and ignore letterboxing", () => {
  const view = { width: 320, height: 200 };
  const wide = { width: 1920, height: 600 };
  const tall = { width: 600, height: 1200 };
  assert.equal(desktopPoint(view, wide, 160, 49), null);
  assert.equal(desktopPoint(view, tall, 109, 100), null);
  assert.deepEqual(desktopPoint(view, wide, 0, 50), { x: 0, y: 0 });
  assert.deepEqual(desktopPoint(view, tall, 210, 200), { x: 999, y: 999 });
  assert.deepEqual(desktopPoint(view, wide, 160, 100), { x: 500, y: 500 });
  assert.equal(desktopPoint(view, wide, NaN, 100), null);
  assert.equal(desktopPoint(view, { width: 0, height: 0 }, 0, 0), null);
});

test("a consumed, late or future-dated desktop frame cannot authorize input", () => {
  assert.equal(freshDesktopFrame(0, 100), false);
  assert.equal(freshDesktopFrame(100, 6099), true);
  assert.equal(freshDesktopFrame(100, 6100), false);
  assert.equal(freshDesktopFrame(100, 99), false);
});

test("shared handoff rules scope options, secrets, blocked return and fresh frames", () => {
  const base = {
    id: "s1",
    bot_id: "tester",
    task: "Renew the domain",
    status: "needs_human",
    created_at: 1,
  };
  const choosing = {
    ...base,
    handoff: {
      id: " h1 ",
      category: "confirmation",
      reason: "Which card?",
      instructions: "Choose one.",
      options: [" Yes ", "", "No", "Yes"],
    },
  };
  const view = handoffView(choosing);
  assert.ok(view);
  assert.equal(view.scope, "s1:h1");
  assert.deepEqual(view.options, ["Yes", "No"]);
  assert.equal(view.secret, false);
  assert.equal(view.canReturn, false);
  assert.equal(view.canReply, false);
  assert.equal(handoffScope(choosing), "s1:h1");
  const choice = handoffOptionAction(choosing, "No");
  assert.deepEqual(choice, { sessionId: "s1", handoffId: "h1", scope: "s1:h1", note: "No" });
  assert.equal(handoffOptionAction(choosing, "Maybe"), null);
  assert.equal(handoffReplyAction(choosing, "free text"), null);
  assert.equal(handoffComposerAction(choosing, "No")?.note, "No");
  assert.equal(handoffComposerAction(choosing, "no"), null);
  assert.equal(handoffStillCurrent(choosing, choice), true);
  assert.equal(
    handoffStillCurrent({ ...choosing, handoff: { ...choosing.handoff, id: "h2" } }, choice),
    false
  );

  const secret = {
    ...base,
    handoff: {
      id: "h2",
      category: "secret",
      reason: "Password",
      instructions: "Enter it on the computer.",
      options: ["Yes"],
    },
  };
  const secretView = handoffView(secret);
  assert.equal(secretView.secret, true);
  assert.equal(secretView.options.length, 0);
  assert.equal(secretView.canReturn, false);
  assert.equal(secretView.canReply, false);
  assert.equal(SECRET_HANDOFF_NOTICE.includes("computer"), true);
  assert.equal(handoffOptionAction(secret, "Yes"), null);
  assert.equal(handoffReplyAction(secret, "hunter2"), null);
  assert.equal(handoffComposerAction(secret, "hunter2"), null);
  assert.equal(handoffReturnAction(secret), null);

  const blocked = {
    ...base,
    handoff: {
      id: "h3",
      category: "blocked",
      reason: "You have desktop control",
      instructions: "Make your changes, then return control.",
      options: [],
    },
  };
  const blockedView = handoffView(blocked);
  assert.equal(blockedView.canReturn, true);
  assert.equal(blockedView.canReply, false);
  assert.deepEqual(handoffReturnAction(blocked), {
    sessionId: "s1",
    handoffId: "h3",
    scope: "s1:h3",
  });
  assert.equal(handoffComposerAction(blocked, "done"), null);
  assert.equal(handoffReplyAction(blocked, "done"), null);

  const question = {
    ...base,
    handoff: {
      id: "h4",
      category: "clarification",
      reason: "Which account?",
      instructions: "",
      options: [],
    },
  };
  assert.deepEqual(handoffReplyAction(question, "  personal  "), {
    sessionId: "s1",
    handoffId: "h4",
    scope: "s1:h4",
    note: "personal",
  });

  assert.equal(handoffView({ ...base, status: "done", handoff: blocked.handoff }), null);
  assert.equal(handoffView({ ...base, handoff: { ...blocked.handoff, id: "  " } }), null);
  assert.equal(handoffReturnAction({ ...base, status: "cancelled", handoff: blocked.handoff }), null);

  assert.equal(shouldResetHandoffInput("", "s1:h1"), false);
  assert.equal(shouldResetHandoffInput("s1:h1", "s1:h2"), true);
  assert.equal(shouldResetHandoffInput("s1:h1", "s1:h1"), false);
  assert.equal(shouldResetHandoffInput("s1:h1", ""), true);

  const now = 10_000;
  const fresh = {
    session: blocked,
    handoffId: "h3",
    frameScope: "s1:h3",
    receivedAt: now - HANDOFF_FRAME_MAX_AGE_MS + 1,
    now,
    online: true,
    busy: false,
  };
  assert.equal(freshFrameEligible(fresh), true);
  assert.equal(freshFrameEligible({ ...fresh, frameScope: null }), false);
  assert.equal(freshFrameEligible({ ...fresh, session: { ...blocked, status: "running" } }), false);
  assert.equal(freshFrameEligible({ ...fresh, receivedAt: now - HANDOFF_FRAME_MAX_AGE_MS - 1 }), false);
  assert.equal(freshFrameEligible({ ...fresh, frameScope: "s1:old" }), false);
  assert.equal(freshFrameEligible({ ...fresh, handoffId: "old" }), false);
  assert.equal(freshFrameEligible({ ...fresh, busy: true }), false);
  assert.equal(freshFrameEligible({ ...fresh, online: false }), false);
  assert.equal(freshFrameEligible({ ...fresh, session: secret, handoffId: "h2", frameScope: "s1:h2" }), false);
  assert.equal(freshFrameEligible({ ...fresh, session: { ...base, status: "done" } }), false);
  assert.equal(freshFrameEligible({ ...fresh, receivedAt: 0 }), false);

  assert.deepEqual(sessionConversation(choosing), { bot: "tester", session: "s1" });
  assert.deepEqual(sessionConversation({ id: "s2" }), { bot: "taskmaster-pa", session: "s2" });
  assert.deepEqual(sessionOpenRequest(choosing, 7), { bot: "tester", session: "s1", nonce: 7 });
});

test("the phone reads aloud exactly as the computer does", () => {
  for (const text of [
    "## Done ✅\n\n- **Fixed** the `login_page` bug\n- See [the docs](https://x.y/z)\n\n| a | b |\n|---|---|\n",
    "I found three flights to Chennai for next Friday, and the cheapest one leaves at six in the morning. It costs 90 euros.",
    "Short.",
  ]) {
    assert.equal(speakable(text), webSpeakable(text));
    assert.deepEqual(speechPieces(speakable(text)), webSpeechPieces(webSpeakable(text)));
  }
});

const both = { id: "m1", name: "Laptop", role: "laptop", token: "device", directUrl: "https://near.example", supabaseUrl: "https://x.supabase.co",
  supabaseAnonKey: "anon", supabaseMachineId: "desk", supabasePhoneToken: "phone", tier: "direct", activeEndpoint: "https://near.example", online: true };

test("a computer kept as two becomes one with both roads", () => {
  const { token, directUrl, activeEndpoint, ...cloud } = both;
  const near = { id: "m1-direct", name: "Laptop", role: "laptop", token, directUrl, tier: "direct", online: true };
  const other = { id: "m2", name: "VM", role: "oracle-vm", token: "t2", directUrl: "https://vm.example", tier: "direct", online: true };
  const joined = joinRoutes([cloud, near, other]);
  assert.deepEqual(joined.map((m) => m.id), ["m1", "m2"]);
  assert.equal(joined[0].token, "device");
  assert.equal(joined[0].directUrl, "https://near.example");
  assert.equal(joined[0].supabaseMachineId, "desk");
  assert.deepEqual(joinRoutes(joined), joined);
  assert.deepEqual(joinRoutes([near]), [near]);
});

test("the direct road wins when both answer, but not without a token for it", async () => {
  const fetchImpl = async (url) => Response.json(String(url).includes("supabase") ? [{ id: "desk", online: true }] : { ok: true });
  assert.equal((await probeMachineTier(both, fetchImpl)).tier, "direct");
  assert.equal((await probeMachineTier({ ...both, token: undefined }, fetchImpl)).tier, "realtime");
});

test("a lost direct road hands over to the cloud and is taken again when it is back", async (t) => {
  t.mock.timers.enable({ apis: ["Date"], now: 1_000_000 });
  let near = "lost";
  const cloudRow = [{ name: "Laptop", project: "", online: true, last_seen_at: new Date().toISOString(), tm_computer_state: [], tm_cloud_state: [] }];
  const seen = [];
  const client = new TaskmasterClient(both, async (url) => {
    seen.push(String(url));
    if (String(url).includes("supabase")) return Response.json(cloudRow);
    if (near === "lost") throw new TypeError("Network request failed");
    if (near === "refused") return Response.json({ error: "a token is required" }, { status: 401 });
    return Response.json(String(url).endsWith("/api/health") ? { ok: true } : { bots: [{ id: "a", name: "A" }], sessions: [] });
  });
  assert.equal((await client.workspace()).route, "cloud");
  near = "open";
  seen.length = 0;
  assert.equal((await client.workspace()).route, "cloud");
  assert.ok(!seen.some((u) => u.includes("near.example")), "it waits before it looks again");
  t.mock.timers.setTime(1_000_000 + 21_000);
  assert.equal((await client.workspace()).route, "cloud");
  await new Promise((r) => setImmediate(r));
  const back = await client.workspace();
  assert.equal(back.route, "direct");
  assert.equal(back.bots[0].id, "a");
  // A token the computer no longer takes ran nothing, so the cloud does the work.
  near = "refused";
  assert.equal((await client.workspace()).route, "cloud");
});

test("a request sent once is never sent again on the other road, and the next one takes it", async () => {
  const posts = [];
  const client = new TaskmasterClient(both, async (url, init) => {
    if (init?.method === "POST") posts.push(String(url));
    if (!String(url).includes("supabase")) throw new TypeError("Network request failed");
    return Response.json(init?.method === "POST" ? [{ id: "c1" }] : [{ status: "done", result_json: { id: "s1", status: "running" } }]);
  });
  await assert.rejects(client.startComputerSession({ task: "Pay" }, { singleAttempt: true }));
  assert.equal(posts.length, 1);
  assert.equal((await client.startComputerSession({ task: "Read" }, { singleAttempt: true })).id, "s1");
  assert.match(posts[1], /supabase/);
});

test("a running turn's words arrive over the direct road, with resets, split frames and an end", async () => {
  const encode = (s) => new TextEncoder().encode(s);
  const wire = 'event: snapshot\ndata: {"id":"s1","status":"running","stream_text":"Hel"}\n\n: keep\n\nevent: text_delta\ndata: {"kind":"text_delta","text":"lo ☀"}\n\n';
  const bytes = encode(wire);
  const rows = [];
  let send;
  const body = new ReadableStream({ start(c) { send = c; } });
  let asked;
  const client = new TaskmasterClient(both, async () => Response.json({}), async (url, init) => { asked = [url, init.headers.Authorization]; return { ok: true, status: 200, body }; });
  const sub = client.subscribeBotMessages("scout", { onMessage: (r) => rows.push(r) }, "s1");
  const pause = (ms) => new Promise((r) => setTimeout(r, ms));
  await pause(5);
  assert.deepEqual(asked, ["https://near.example/api/computer/sessions/s1/stream", "Bearer device"]);
  send.enqueue(bytes.slice(0, bytes.length - 6));
  send.enqueue(bytes.slice(bytes.length - 6));
  await pause(140);
  assert.deepEqual(rows.map((r) => r.text), ["Hel", "Hello ☀"]);
  assert.equal(rows[0].message_key, "s1:reply");
  send.enqueue(encode('event: text_reset\ndata: {"kind":"text_reset"}\n\n'));
  await pause(140);
  assert.equal(rows.at(-1).text, "");
  send.enqueue(encode('event: snapshot\ndata: {"id":"s1","status":"done","final_reply":"Done."}\n\n'));
  await pause(10);
  assert.equal(rows.at(-1).text, "Done.");
  assert.equal(rows.at(-1).via, "typed");
  sub.close();
});

test("code goes over the direct road only, and only to where code is", async () => {
  const seen = [];
  const fetchImpl = async (url, init) => { seen.push([init.method, url, init.headers.Authorization, init.body]); return new Response(JSON.stringify({ ok: 1 }), { status: 200 }); };
  const direct = new TaskmasterClient({ id: "m", name: "PC", role: "laptop", tier: "direct", online: true, token: "t", activeEndpoint: "http://192.168.1.9:7077", directUrl: "http://192.168.1.9:7077" }, fetchImpl);
  assert.deepEqual(await direct.code("PATCH", "/api/code/threads/a", { done: true }), { ok: 1 });
  assert.deepEqual(seen, [["PATCH", "http://192.168.1.9:7077/api/code/threads/a", "Bearer t", '{"done":true}']]);
  for (const path of ["/api/settings", "/api/codex", "/api/code/../settings", "/api/code/%2e%2e/settings", "http://x/api/code"]) await assert.rejects(direct.code("GET", path), /Unsupported/);
  const cloud = new TaskmasterClient({ id: "m", name: "PC", role: "laptop", tier: "relay", online: true, supabaseUrl: "https://x.supabase.co", supabaseAnonKey: "k", supabaseMachineId: "m" }, fetchImpl);
  await assert.rejects(cloud.code("GET", "/api/code"), /direct connection/);
  assert.equal(seen.length, 1);
});

test("a notification's address names its chat", () => {
  assert.deepEqual(chatOf("/?bot=scout&turn=comp-1"), { bot: "scout", session: "comp-1" });
  assert.deepEqual(chatOf("/?bot=scout"), { bot: "scout", session: undefined });
  assert.deepEqual(chatOf("/code/20270101-ab12"), { bot: "", code: "20270101-ab12" });
  assert.equal(chatOf("/code/a/../b"), null);
  assert.equal(chatOf("/runs/r1"), null);
  assert.equal(chatOf(undefined), null);
});

const roadId = "ab".repeat(32);
const roadOf = { id: roadId, relay: "https://aps1-1.relay.n0.iroh.link.", near: ["192.168.1.6:44154", "[2001:db8::1]:45501"] };

test("a pairing link for the phone's own road needs no address, and nothing odd in it is believed", async () => {
  const { readRoad } = await import("../src/transport/road.ts");
  const link = `taskmaster://pair#link=${roadId}&relay=${encodeURIComponent(roadOf.relay)}&near=${encodeURIComponent(roadOf.near.join(","))}&code=ABC&name=desk&machine=m1`;
  const offer = scanOffer(link);
  assert.deepEqual(offer.road, roadOf);
  assert.equal(offer.code, "ABC");
  assert.equal(offer.cloudId, "m1");
  assert.equal(offer.directUrl, undefined);
  assert.equal(readRoad("short", roadOf.relay, []), undefined);
  assert.deepEqual(readRoad(roadId, "http://plain.example", ["evil.example:80", "10.0.0.1:1", 7]), { id: roadId, relay: undefined, near: ["10.0.0.1:1"] });
});

test("the phone's own road is taken when no near address answers, by its name and never by its port", async () => {
  const { provideRoad } = await import("../src/transport/road.ts");
  const { TaskmasterClient } = await import("../src/transport/client.ts");
  const asked = [];
  let port = 5001;
  provideRoad(async () => `http://127.0.0.1:${port}`);
  const net = async (url, init) => {
    asked.push([String(url), init?.headers?.Authorization ?? init?.headers?.get?.("Authorization")]);
    if (String(url).startsWith("http://192.168.")) throw new Error("another network");
    return { ok: true, status: 200, headers: new Headers(), json: async () => ({ ok: true, runs: [] }), text: async () => "{}" };
  };
  const machine = { id: "a", name: "a", role: "laptop", tier: "offline", online: false, token: "t", directUrl: "http://192.168.1.6:4773", road: roadOf };
  const found = await probeMachineTier(machine, net);
  assert.equal(found.tier, "direct");
  assert.equal(found.activeEndpoint, "road:" + roadId);

  // The app started again: the old port may belong to anything now, and gets nothing.
  provideRoad(async () => `http://127.0.0.1:${port}`);
  port = 5002;
  asked.length = 0;
  const client = new TaskmasterClient({ ...machine, ...found }, net);
  await client.listRuns();
  assert.ok(asked.length > 0 && asked.every(([url]) => !url.includes(":5001")));
  assert.ok(asked.some(([url]) => url.startsWith("http://127.0.0.1:5002/api/runs")));
  provideRoad(null);
});

test("a computer that was reached says where else it can be found, and that it stopped", async () => {
  const answer = (body) => async () => ({ ok: true, json: async () => body });
  const machine = { id: "a", name: "a", role: "laptop", tier: "direct", online: true, token: "t" };
  assert.deepEqual(await learnRoad(machine, "http://192.168.1.6:4773", answer({ anywhere: { on: true, address: roadOf } })), roadOf);
  assert.equal(await learnRoad(machine, "http://192.168.1.6:4773", answer({ anywhere: { on: false, address: null } })), null);
  assert.equal(await learnRoad(machine, "http://192.168.1.6:4773", answer({})), undefined);
  assert.equal(await learnRoad(machine, "https://cloud.example", async () => { throw new Error("gone"); }), undefined);
});

test("a fetched page is used only when it is whole, newer and made for this shell", async () => {
  const { savedPage, startPage, wantsApp, wantsPage } = await import("../src/updateLogic.ts");
  const raw = (over) => JSON.stringify({ made: 20, needs: 1, html: "<b>__TM_HOST__</b>", ...over });
  const inside = { made: 10 };
  assert.equal(savedPage(raw(), inside, 1).made, 20);
  for (const bad of [null, "", "{", raw({ made: 10 }), raw({ needs: 2 }), raw({ html: "<b></b>" }), raw({ made: "20" })]) {
    assert.equal(savedPage(bad, inside, 1), null);
  }

  // Started twice without coming up, it is not started or fetched again. A newer one is.
  const first = startPage(null, 20);
  const second = startPage(first, 20);
  assert.equal(second.tries, 2);
  assert.equal(startPage(second, 20), "bad");
  const offer = { made: 20, needs: 1, sign: "x", size: 9 };
  assert.equal(wantsPage(offer, 10, 1, second), false);
  assert.equal(wantsPage({ ...offer, made: 30 }, 10, 1, second), true);
  assert.equal(wantsPage(offer, 10, 1, null), true);
  assert.equal(wantsPage(offer, 20, 1, null), false);
  assert.equal(wantsPage({ ...offer, needs: 2 }, 10, 1, null), false);
  assert.equal(wantsPage(undefined, 10, 1, null), false);
  const good = { made: 20, tries: 0, good: 20 };
  assert.equal(startPage(good, 20), good);

  assert.equal(wantsApp({ code: 10, version: "2.12.0", size: 5 }, 9), true);
  assert.equal(wantsApp({ code: 9, version: "2.11.0", size: 5 }, 9), false);
  assert.equal(wantsApp({ code: 10, version: "2.12.0", size: 5 }, 9, "10/5"), false);
  assert.equal(wantsApp({ code: 10, version: "2.12.0", size: 6 }, 9, "10/5"), true);
});

test("the app offer is asked only over a direct road", async () => {
  const asked = [];
  const fetchImpl = async (url, init) => {
    asked.push([url, init.headers.Authorization]);
    return new Response(JSON.stringify({ page: { made: 1, needs: 1, sign: "x", size: 1 } }));
  };
  const machine = { id: "m", name: "PC", token: "t", tier: "direct", activeEndpoint: "http://127.0.0.1:9", online: true };
  const offer = await new TaskmasterClient(machine, fetchImpl).appOffer();
  assert.deepEqual([offer.base, offer.token, offer.page.made], ["http://127.0.0.1:9", "t", 1]);
  assert.deepEqual(asked, [["http://127.0.0.1:9/api/phone/app", "Bearer t"]]);
  assert.equal(await new TaskmasterClient({ ...machine, tier: "relay" }, fetchImpl).appOffer(), null);
  assert.equal(asked.length, 1);
});

test("the phone listens only to computers it can ask on its own", async () => {
  const { followed } = await import("../src/noticeLogic.ts");
  const road = { id: "ab", near: ["192.168.1.4:9"] };
  assert.deepEqual(followed([
    { id: "a", name: "PC", token: "t", road, directUrl: "http://192.168.1.4:47737/" },
    { id: "b", name: "Cloud only", supabaseMachineId: "x" },
    { id: "c", name: "Nowhere", token: "t" },
    { id: "d", name: "Tail", token: "u", tailscaleUrl: "https://pc.ts.net" },
  ]), [
    { id: "a", name: "PC", token: "t", urls: ["http://192.168.1.4:47737"], road: { id: "ab", relay: null, near: ["192.168.1.4:9"] } },
    { id: "d", name: "Tail", token: "u", urls: ["https://pc.ts.net"] },
  ]);
});

test("AFK Mode goes over whichever road there is", async () => {
  const asked = [];
  const fetchImpl = async (url, init) => { asked.push([url, init.method, init.body]); return new Response("{}"); };
  const machine = { id: "m", name: "PC", token: "t", tier: "direct", activeEndpoint: "http://127.0.0.1:9", online: true };
  await new TaskmasterClient(machine, fetchImpl).setAfk("tester", true);
  assert.deepEqual(asked, [["http://127.0.0.1:9/api/bots/tester/afk", "POST", '{"on":true}']]);
});

const { demoClient, DEMO } = await import("../src/transport/demo.ts");
const { sendReport } = await import("../src/play.ts");
const { policy } = await import("../src/privacy.ts");

test("the sample computer answers without a network and says that it is a sample", async () => {
  const client = demoClient(DEMO);
  const { bots, sessions, online } = await client.workspace();
  assert.equal(online, true);
  assert.ok(bots.length > 3 && sessions.some((s) => s.status === "needs_human"));
  const real = Date.now;
  try {
    const begun = await client.startComputerSession({ task: "Water the plants", bot_id: "scout-bot" });
    assert.equal(begun.status, "running");
    Date.now = () => real() + 30_000;
    const done = await client.getComputerSession(begun.id);
    assert.equal(done.status, "done");
    assert.match(done.final_reply, /sample answer/);
  } finally {
    Date.now = real;
  }
  await assert.rejects(client.createRoutine({}), /This is a sample/);
  assert.equal(await client.appOffer(), null);
});

test("a report needs a reason, and a build without an address refuses it", async () => {
  await assert.rejects(sendReport({ text: "x" }, async () => {}), /Choose what is wrong/);
  await assert.rejects(sendReport({ reason: "Hateful", text: "x" }, async () => {}), /no address/);
});

test("only the app from the person's own computer speaks of the calendar", () => {
  assert.match(JSON.stringify(policy("", false)), /Calendar/);
  assert.doesNotMatch(JSON.stringify(policy("", true)), /Calendar/);
});

test("calls stay off until the person turns them on, also for what an older app kept", async () => {
  const { wishOf } = await import("../src/noticeLogic.ts");
  assert.deepEqual(wishOf({ on: true, said: false }), { on: true, said: false, calls: false });
  assert.deepEqual(wishOf({ calls: true }), { on: true, said: true, calls: true });
});

test("the app asks for what is missing once, and then follows the person's own switches", async () => {
  const { setupSteps, askNow, LATER_MS } = await import("../src/noticeLogic.ts");
  const fresh = { on: true, said: true, calls: false, allowed: false, battery: false, fullScreen: false, reach: true, mic: false, data: false, maker: "Xiaomi" };
  assert.deepEqual(setupSteps(fresh, {}), ["notify", "mic", "calls", "screen", "battery", "data", "maker"]);
  const ready = { ...fresh, calls: true, allowed: true, battery: true, fullScreen: true, mic: true, data: true };
  assert.deepEqual(setupSteps(ready, { maker: true }), []);
  // Someone who switched calls off after the setup is not asked for them, nor for what only calls need.
  assert.deepEqual(setupSteps({ ...ready, calls: false, fullScreen: false, mic: false }, { done: true, maker: true }), []);
  assert.deepEqual(setupSteps({ ...ready, fullScreen: false }, { done: true, maker: true }), ["screen"]);
  assert.deepEqual(setupSteps({ ...ready, on: false, allowed: false }, { done: true, maker: true }), []);
  assert.deepEqual(setupSteps({ ...fresh, reach: false }, {}), []);
  assert.deepEqual(setupSteps({ ...fresh, fullScreen: undefined }, {}), [], "an older app cannot ring");
  assert.equal(askNow(["mic"], {}, 5e12), true);
  assert.equal(askNow(["mic"], { later: 5e12 - 1000 }, 5e12), false);
  assert.equal(askNow(["mic"], { later: 5e12 - LATER_MS - 1 }, 5e12), true);
  assert.equal(askNow([], {}, 5e12), false);
});

test("a file tells how far it is, and a lost line is an error at once", async () => {
  const machine = { id: "m", name: "PC", token: "t", tier: "direct", activeEndpoint: "http://127.0.0.1:9", online: true };
  const before = globalThis.XMLHttpRequest;
  let how = "ok";
  const sent = [];
  globalThis.XMLHttpRequest = class {
    upload = {};
    headers = {};
    open(method, url) { sent.push([method, url, this.headers]); }
    setRequestHeader(key, value) { this.headers[key] = value; }
    abort() { this.onabort(); }
    send(body) {
      sent.push(JSON.parse(body));
      queueMicrotask(() => {
        this.upload.onprogress({ loaded: 5, total: 10 });
        if (how === "lost") return this.onerror();
        this.upload.onprogress({ loaded: 10, total: 10 });
        this.status = how === "ok" ? 200 : 413;
        this.responseText = how === "ok" ? '{"id":"doc-1","title":"a.txt"}' : '{"error":"Too big"}';
        this.onload();
      });
    }
  };
  try {
    const client = new TaskmasterClient(machine, async () => { throw new Error("not this way"); });
    const parts = [];
    assert.equal((await client.sendFile("a.txt", "eA==", (p) => parts.push(p))).id, "doc-1");
    assert.deepEqual(parts, [0.5, 1]);
    assert.deepEqual(sent[0].slice(0, 2), ["POST", "http://127.0.0.1:9/api/computer/files"]);
    assert.equal(sent[0][2].Authorization, "Bearer t");
    assert.deepEqual(sent[1], { name: "a.txt", data_base64: "eA==" });
    how = "lost";
    await assert.rejects(client.sendFile("a.txt", "eA==", () => {}), /connection broke/);
    how = "big";
    await assert.rejects(client.sendFile("a.txt", "eA==", () => {}), /Too big/);
  } finally {
    globalThis.XMLHttpRequest = before;
  }
});

test("Talk speaks with the computer's voice and falls back to the phone's own", async () => {
  const { speakThroughDesk } = await import("../src/voice/deskTalk.ts");
  const text = "The first build is ready for you now. The second one still needs a decision from you.";
  const run = async ({ fail = -1, cutAt = -1 } = {}) => {
    const log = [];
    let made = 0;
    let played = 0;
    await speakThroughDesk(
      { synthesizeSpeech: async (t) => { if (made++ === fail) throw new Error("gone"); return { wavBase64: "wav:" + t, cloudFallback: false }; } },
      { playDesk: async (_wav, last) => { log.push(last ? "last" : "more"); return played++ !== cutAt; }, sayLive: async (t) => { log.push("own:" + t); } },
      text, () => true,
    );
    return log;
  };
  assert.deepEqual(await run(), ["more", "last"]);
  assert.deepEqual(await run({ cutAt: 0 }), ["more"]);
  assert.deepEqual(await run({ fail: 1 }), ["more", "own:The second one still needs a decision from you."]);
  assert.deepEqual(await run({ fail: 0 }), ["own:" + text]);
});

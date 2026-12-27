import { expect, test, type Page } from "@playwright/test";
import { resolve } from "node:path";

async function serveBuild(page: Page, origin: string) {
  if (!process.env.CLOUD_TEST_ORIGIN) {
    await page.route(origin + "/**", (route) => {
      const path = new URL(route.request().url()).pathname.slice(1) || "index.html";
      return route.fulfill({ path: resolve("cloud/dist", path) });
    });
  }
}

/** What coming back to the page does: it asks the computer again. */
const again = (page: Page) => page.evaluate(() => window.dispatchEvent(new Event("pageshow")));

test("claim a phone, browse bots, send a task, reconnect, and handle revocation", async ({ page }) => {
  test.setTimeout(35000);
  const origin = process.env.CLOUD_TEST_ORIGIN || "https://phone.test";
  await serveBuild(page, origin);
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 360, height: 780 });
  let clicks = 0;
  let frames = 0;
  const screenHashes: Array<string | undefined> = [];
  const screenResults = new Map<string, unknown>();
  let voiceStarts = 0;
  let emit: ((text: string, via: string) => void) | undefined;
  await page.routeWebSocket("wss://fixture.supabase.co/**", socket => {
    socket.onMessage(raw => {
      const msg = JSON.parse(String(raw));
      if (msg.event !== "phx_join") return;
      expect(msg.payload.access_token).toBe("phone-session");
      emit = (text, via) => socket.send(JSON.stringify({
        event: "postgres_changes", payload: { data: { table: "tm_bot_messages", record: {
          machine_id: "tm-fixture", session_id: "job", bot_id: "tester", role: "assistant",
          message_key: "job:reply", text, via, seq: 42,
        } } },
      }));
    });
  });
  const issuer = "https://connect.test";
  const consent = new URL("/oauth/mcp/authorize", issuer);
  consent.search = new URLSearchParams({ state: "test-state", redirect_uri: origin + "/", resource: issuer + "/mcp" }).toString();
  await page.route(issuer + "/**", route => route.fulfill({ body: "Review access" }));
  let finishes = 0;
  let claims = 0,
    posts = 0,
    revoked = false,
    offline = false;
  const now = () => new Date().toISOString();
  const session = (id: string, task: string, status: string, extra: Record<string, unknown> = {}) => ({
    id,
    bot_id: "tester",
    bot_name: "Scout",
    task,
    status,
    created_at: Date.now() / 1000 - 60,
    ...extra,
  });
  await page.route("https://fixture.supabase.co/**", (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname.split("/").pop();
    const json = (body: unknown) =>
      route.fulfill({ json: body, headers: { "access-control-allow-origin": "*" } });
    if (path === "token")
      return json({ access_token: "phone-session", refresh_token: "refresh", expires_in: 3600 });
    expect(req.headers().authorization).toBe("Bearer phone-session");
    if (path === "claim_phone_pairing") {
      claims++;
      return json({ ok: true });
    }
    if (path === "tm_machines") {
      if (revoked) return json([]);
      const stamp = offline ? new Date(0).toISOString() : now();
      return json([
        {
          name: "Laptop",
          project: "/work",
          online: !offline,
          last_seen_at: stamp,
          tm_computer_state: [
            {
              updated_at: stamp,
              sessions_json: [
                session("wait-1", "Renew the domain", "needs_human", {
                  handoff: {
                    id: "h1",
                    category: "question",
                    reason: "Which card should I use?",
                    instructions: "Reply with a card.",
                  },
                }),
                session("done-1", "Book the room", "done", { final_reply: "Room booked for Thursday." }),
              ],
            },
          ],
          tm_cloud_state: [
            {
              namespace: "bots",
              updated_at: stamp,
              bots: [
                { id: "taskmaster-pa", name: "Taskmaster", tagline: "Your main assistant" },
                { id: "tester", name: "Scout", tagline: "Checks fixtures" },
              ],
            },
          ],
        },
      ]);
    }
    if (path === "tm_commands" && req.method() === "POST") {
      const { kind, payload_json } = req.postDataJSON();
      if (kind === "computer.start" && payload_json.task === "review the README") {
        expect(payload_json.bot_id).toBe("tester");
        voiceStarts++;
        return json([{ id: "voice-job" }]);
      }
      if (kind === "t3_code.status") return json([{ id: "t3-status" }]);
      if (kind === "push.phone") {
        if (payload_json.action === "key") return json([{ id: "vapid" }]);
        expect(payload_json.subscription).toMatchObject({ endpoint: "https://fcm.googleapis.com/test", auth: "auth", p256dh: "public" });
        return json([{ id: "registered" }]);
      }
      if (kind === "t3_code.auth.start") {
        expect(payload_json.origin).toBe(origin);
        return json([{ id: "start" }]);
      }
      if (kind === "t3_code.auth.finish") {
        expect(payload_json).toMatchObject({ state: "test-state", code: "once", iss: issuer });
        finishes++;
        return json([{ id: "finish" }]);
      }
      if (kind === "computer.act" && payload_json.action === "phone_takeover") {
        expect(payload_json.session_id).toBe("job");
        return json([{id:"click"}]);
      }
      if (kind === "computer.act") {
        expect(payload_json).toMatchObject({ action: "phone_click", session_id: "wait-1", handoff_id: "h1", click_id: expect.stringMatching(/^[a-f0-9]{32}$/) });
        expect(Math.abs(payload_json.x - 500)).toBeLessThan(10);
        clicks++;
        return json([{ id: "click" }]);
      }
      if (kind === "voice.speak") return json([{ id: "no-voice" }]);
      if (kind === "dexter.status") return json([{ id: "dexter" }]);
      if (kind === "computer.screen") {
        expect(payload_json.source).toBe("desktop");
        screenHashes.push(payload_json.since_hash);
        const id = "frame-" + ++frames;
        screenResults.set(id, payload_json.since_hash === "desktop-hash-1"
          ? { mime: "image/png", hash: "desktop-hash-1", unchanged: true }
          : { mime: "image/png", hash: "desktop-hash-1", unchanged: false,
              data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=" });
        return json([{ id }]);
      }
      if (kind === "computer.providers") return json([{ id: "providers" }]);
      if (kind === "computer.ask") {
        expect(payload_json).toMatchObject({ session_id: "job", allow_model: false });
        return json([{ id: "progress" }]);
      }
      posts++;
      expect(req.postDataJSON()).toMatchObject({
        machine_id: "tm-fixture",
        kind: "computer.start",
        payload_json: { task: "Check fixture", bot_id: "tester", harness: "codex", model: "example" },
      });
      return json([{ id: "one" }]);
    }
    if (path === "tm_commands" && req.url().includes("id=eq.click"))
      return json([{ status: "done", result_json: { ok: true } }]);
    if (path === "tm_commands" && req.url().includes("id=eq.no-voice"))
      return json([{ status: "failed", error: "This computer has no voice installed." }]);
    if (path === "tm_commands" && req.url().includes("id=eq.dexter"))
      return json([{ status: "done", result_json: { dexter: { installed: true, running: false } } }]);
    if (path === "tm_commands" && req.url().includes("id=eq.frame-")) {
      const id = new URL(req.url()).searchParams.get("id")?.replace(/^eq\./, "") ?? "";
      return json([{ status: "done", result_json: screenResults.get(id) }]);
    }
    if (path === "tm_commands" && req.url().includes("id=eq.voice-job"))
      return json([{status:"done",result_json:{id:"voice-run",status:"running",bot_id:"tester",task:"review the README"}}]);
    if (path === "tm_computer_state") return json([{sessions_json:[{id:"voice-run",status:"done",final_reply:"The setup command is outdated.",task:"review the README"}]}]);
    if (path === "tm_commands" && req.url().includes("id=eq.t3-status"))
      return json([{ status: "done", result_json: { t3_code: { mcp_reachable: !!finishes, discovered_tools: finishes ? ["threads"] : [] } } }]);
    if (path === "tm_commands" && req.url().includes("id=eq.vapid"))
      return json([{ status: "done", result_json: { key: "test-key" } }]);
    if (path === "tm_commands" && req.url().includes("id=eq.providers"))
      return json([{ status: "done", result_json: { providers: [
        { id: "codex", installed: true, name: "Codex", models: [{ id: "example", name: "Example" }] },
      ] } }]);
    if (path === "tm_commands" && req.url().includes("id=eq.progress"))
      return json([{ status: "done", result_json: { aside: {
        ts: Date.now() / 1000, question: "How is it going?", answer: "Reading the fixture."
      } } }]);
    if (path === "tm_commands" && req.url().includes("id=eq.start"))
      return json([{ status: "done", result_json: { authorize_url: consent.href } }]);
    if (path === "tm_commands" && req.url().includes("id=eq.finish"))
      return json([{ status: "done", result_json: { connected: true } }]);
    if (path === "tm_commands")
      return json([{ status: "done", result_json: { id: "job", task: "Check fixture", status: "running", created_at: Date.now() / 1000 } }]);
    if (path === "tm_runs") return json([]);
    if (path === "tm_interactions") return json([]);
    if (path === "tm_cloud_state") return json([{state_json:{bots:[{id:"tester",name:"Scout"}]}}]);
    return json([]);
  });
  const fragment = Buffer.from(
    JSON.stringify({
      url: "https://fixture.supabase.co",
      anonKey: "sb_publishable_test",
      machineId: "tm-fixture",
      machineName: "Laptop",
      email: "phone@example.invalid",
      password: "private-pass",
      code: "one-time",
    }),
  ).toString("base64url");
  await page.goto(origin + "/#pair=" + fragment);
  await expect(page.getByText("Connect to Laptop?")).toBeVisible();
  expect(page.url()).toBe(origin + "/");
  await page.getByText("Connect this phone").click();
  // The directory reuses the main app's bots screen: main assistant first, then bots.
  await expect(page.getByRole("button", { name: "Chat with Taskmaster" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Chat with Scout" })).toContainText("Asks you");
  // Without a microphone of its own the page uses the browser's speech. Feed final transcripts through the real review and relay client.
  await page.evaluate(() => {
    Object.defineProperty(navigator, "mediaDevices", { value: { getUserMedia: async () => { throw new DOMException("No microphone", "NotFoundError"); } } });
    const turns = ["Ask Scout to review the README", "confirm"];
    Object.defineProperty(window, "SpeechRecognition", {value:class {
      onresult?: (event:unknown)=>void;
      start(){ this.onresult?.({results:[[{transcript:turns.shift()}]]}); }
      abort(){}
    }});
    Object.defineProperty(window,"speechSynthesis",{value:{cancel(){},speak(u:SpeechSynthesisUtterance){u.onend?.(new Event("end") as SpeechSynthesisEvent);}}});
  });
  await page.getByRole("button",{name:"Talk",exact:true}).click();
  const voice = page.getByRole("dialog",{name:"Voice mode"});
  await voice.getByText("Tap to speak").click();
  await expect(voice.getByText(/Send to Scout/)).toBeVisible();
  expect(voiceStarts).toBe(0);
  await voice.getByText("Tap to speak").click();
  await expect(voice.getByText(/Scout started/)).toBeVisible();
  await expect(voice.getByText(/The setup command is outdated/)).toBeVisible({timeout:8000});
  expect(voiceStarts).toBe(1);
  await voice.getByText("Close").click();
  await page.evaluate(() => {
    Object.defineProperty(Notification, "requestPermission", { value: async () => "granted" });
    Object.defineProperty(navigator, "serviceWorker", { value: {
      register: async () => {},
      ready: Promise.resolve({ pushManager: {
        getSubscription: async () => null,
        subscribe: async ({ applicationServerKey }: PushSubscriptionOptionsInit) => {
          if (applicationServerKey !== "test-key") throw new Error("Wrong push key");
          return { endpoint: "https://fcm.googleapis.com/test", toJSON: () => ({ keys: { auth: "auth", p256dh: "public" } }) };
        },
      } }),
    } });
  });
  await page.getByRole("button", { name: /^Connections/ }).click();
  await page.getByRole("button", { name: "Bot notifications" }).click();
  await expect(page.getByText("Bot notifications on")).toBeVisible();
  // History keeps earlier conversations out of the bots home. Inbox surfaces handoffs.
  await page.getByRole("button", { name: /Inbox$/ }).click();
  await expect(page.getByText("Which card should I use?")).toBeVisible();
  await page.getByRole("button", { name: /History$/ }).click();
  await expect(page.getByRole("heading", { name: "History", exact: true })).toBeVisible();
  await expect(page.getByText("Book the room")).toBeVisible();
  await page.getByRole("searchbox", { name: "Search history" }).fill("domain");
  await expect(page.getByText("Renew the domain")).toBeVisible();
  await expect(page.getByText("Book the room")).toHaveCount(0);

  // Chat with Scout, send a task, and keep the draft once it starts.
  await page.getByRole("button", { name: /Bots$/ }).click();
  await page.getByRole("button", { name: "Chat with Scout" }).click();
  await page.getByRole("button", { name: "Chat options" }).click();
  await page.getByRole("switch", { name: /Show desktop when/ }).click();
  await page.getByRole("combobox", { name: "Provider" }).selectOption("codex");
  await page.getByRole("combobox", { name: "Model" }).selectOption("example");
  await page.keyboard.press("Escape");
  await page.getByText("Send one click").click();
  await expect(page.getByLabel(/Live stream/)).toHaveCount(0);
  await page.getByAltText("Computer desktop").click();
  await expect(page.getByText("Desktop clicked")).toBeVisible();
  await page.getByAltText("Computer desktop").click();
  expect(clicks).toBe(1);
  await page.getByText("Close screen").click();
  frames = 0;
  screenHashes.length = 0;
  await page.getByLabel("Task", { exact: true }).fill("Check fixture");
  await page.getByLabel("Send task").click();
  await expect(page.getByLabel("Guidance", { exact: true })).toBeVisible();
  expect(posts).toBe(1);
  await expect(page.getByText("Check fixture").first()).toBeVisible();
  await page.getByLabel("Watch desktop").click();
  await expect(page.getByAltText("Computer desktop")).toBeVisible();
  await page.getByText("Request control", {exact:true}).click();
  await expect(page.getByText("Cancel request", {exact:true})).toBeVisible();
  await page.getByText("Cancel request", {exact:true}).click();
  await page.getByLabel("Guidance", { exact: true }).fill("Keep this draft");
  await expect(page.getByText("Dexter installed · idle")).toBeVisible();
  await expect(page.getByText("Send one click")).toHaveCount(0);
  await expect.poll(() => frames).toBe(2);
  expect(screenHashes[0]).toBeUndefined();
  expect(screenHashes[1]).toBe("desktop-hash-1");
  await expect(page.getByAltText("Computer desktop")).toBeVisible();
  await page.getByText("Close screen").click();
  await expect(page.getByAltText("Computer desktop")).toHaveCount(0);
  await page.getByRole("button", { name: "Check progress" }).click();
  await expect(page.getByText("Reading the fixture.")).toBeVisible();
  await expect.poll(() => Boolean(emit)).toBe(true);
  emit!("The first words", "local-stream");
  await expect(page.getByText("The first words", { exact: true })).toBeVisible();
  emit!("The first words and more", "local-stream");
  await expect(page.getByText("The first words and more")).toBeVisible();
  emit!("The final answer", "typed");
  await expect(page.getByText("The final answer", { exact: true })).toHaveCount(1);
  await expect(page.getByText("The first words and more")).toHaveCount(0);
  await expect.poll(async () => {
    const update = await page.getByText("Reading the fixture.").boundingBox();
    const composer = await page.locator(".cloud-composer").boundingBox();
    return update && composer && update.y + update.height <= composer.y;
  }).toBe(true);
  await expect(page.getByLabel("Guidance", { exact: true })).toHaveValue("Keep this draft");
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  expect(await page.evaluate(() => JSON.stringify(localStorage))).not.toContain("private-pass");
  await page.reload();
  await expect(page.getByRole("button", { name: "Chat with Scout" })).toBeVisible();
  expect(claims).toBe(1);
  for (const tab of ["Inbox", "History", "Routines", "Bots"]) {
    await page.getByRole("button", { name: new RegExp(tab + "$") }).click();
    await expect(page.getByRole("heading", { name: tab, exact: true, level: 1 })).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  }
  await page.getByRole("button", { name: /Inbox$/ }).click();
  for (const [query, message] of [
    ["state=invalid&code=wrong", "Sign-in expired"],
    ["state=test-state&error=access_denied", "sign-in cancelled"],
    ["state=test-state&code=once&iss=" + encodeURIComponent(issuer), "tools verified"],
  ] as const) {
    await page.getByRole("button", { name: "Connect T3 Code" }).click();
    await expect(page).toHaveURL(consent.href);
    await page.goto(origin + "/?" + query);
    await expect(page.getByText(message)).toBeVisible();
    expect(page.url()).toBe(origin + "/");
  }
  expect(finishes).toBe(1);
  await page.getByRole("button", { name: "Bots", exact: true }).click();
  offline = true;
  await expect(async () => {
    await again(page);
    await expect(page.getByText(/Laptop is offline/)).toBeVisible({ timeout: 700 });
  }).toPass({ timeout: 8000 });
  await page.getByRole("button", { name: "Chat with Scout" }).click();
  await page.getByLabel("Task", { exact: true }).fill("Wait until online");
  // It waits for the computer: nothing is sent, and it can be taken back.
  await page.getByLabel("Send when your computer is back").click();
  await expect(page.locator(".ph-queued")).toContainText("Wait until online");
  await page.getByRole("button", { name: "Remove" }).click();
  await expect(page.locator(".ph-queued")).toHaveCount(0);
  expect(posts).toBe(1);
  revoked = true;
  await expect(async () => {
    await again(page);
    await expect(page.getByText(/Access was revoked/)).toBeVisible({ timeout: 700 });
  }).toPass({ timeout: 8000 });
  await expect(page.getByRole("button", { name: "Chat with Scout" })).toHaveCount(0);
});

test("lite phones skip loading the 3D avatar bundle", async ({ page }) => {
  const origin = process.env.CLOUD_TEST_ORIGIN || "https://lite.test";
  await serveBuild(page, origin);
  await page.emulateMedia({ reducedMotion: "reduce" });
  const scripts: string[] = [];
  page.on("request", (req) => {
    if (req.resourceType() === "script") scripts.push(req.url());
  });
  await page.addInitScript(() => {
    try {
      localStorage.setItem(
        "taskmaster.cloud.v1",
        JSON.stringify({
          id: "tm-fixture",
          name: "Laptop",
          role: "laptop",
          supabaseUrl: "https://fixture.supabase.co",
          supabaseAnonKey: "sb_publishable_test",
          supabaseMachineId: "tm-fixture",
          supabasePhoneToken: "phone-session",
          tier: "relay",
          online: false,
        }),
      );
    } catch {
      /* the app frame has the origin storage */
    }
  });
  const now = new Date().toISOString();
  await page.route("https://fixture.supabase.co/**", (route) => {
    if (new URL(route.request().url()).pathname.endsWith("/token"))
      return route.fulfill({
        json: { access_token: "phone-session", refresh_token: "refresh", expires_in: 3600 },
        headers: { "access-control-allow-origin": "*" },
      });
    return route.fulfill({
      json: [
        {
          name: "Laptop",
          project: "/work",
          online: true,
          last_seen_at: now,
          tm_computer_state: [{ updated_at: now, sessions_json: [] }],
          tm_cloud_state: [{ namespace: "bots", updated_at: now, bots: [{ id: "taskmaster-pa", name: "Taskmaster" }] }],
        },
      ],
      headers: { "access-control-allow-origin": "*" },
    });
  });
  await page.goto(origin + "/");
  await expect(page.getByRole("button", { name: "Chat with Taskmaster" })).toBeVisible();
  await expect(page.locator(".ph-stage .ph-face")).toBeVisible();
  await expect(page.locator(".ph-stage canvas")).toHaveCount(0);
  // Give the dynamic import time to fire if it were going to.
  await page.waitForTimeout(400);
  expect(scripts.filter((url) => /engine|three/.test(url))).toEqual([]);
});

test("embedded phone uses shared portraits, handles two routes and keeps projects in Devices", async ({page}) => {
  const { readFileSync } = await import("node:fs");
  const { html } = JSON.parse(readFileSync(resolve("../mobile/phone-shell.json"), "utf8"));
  const hosts = [{id:"cloud",name:"Laptop",cloud:true},{id:"direct",name:"Laptop",direct:true}];
  const actions: string[] = [];
  await page.setViewportSize({width:360,height:780});
  await page.emulateMedia({reducedMotion:"reduce"});
  await page.exposeFunction("fromPhone", async (raw:string) => {
    const {id,action,args} = JSON.parse(raw);
    actions.push(action+":"+args.join());
    if (action === "getT3CodeStatus") await page.evaluate(id => window.tmReceive?.({id, value:{mcp_reachable:true,discovered_tools:["threads"]}}),id);
    if (action === "cloudWorkspace") await page.evaluate(id => window.tmReceive?.({id, value:{
      name:"Laptop", online:true,current:true,project:"old-project",
      sessions:[{bot_id:"retired",id:"1",task:"Retired task",status:"done",created_at:1}],
      bots:[{id:"taskmaster-pa",name:"Taskmaster",avatar:"/icon.png"},{id:"helper",name:"Helper",model_3d:"nova"}]
    }}), id);
  });
  await page.addInitScript(() => {
    window.ReactNativeWebView = {postMessage: (window as unknown as {fromPhone:(m:string)=>void}).fromPhone};
  });
  const errors: string[] = [];
  page.on("pageerror", e => errors.push(e.message));
  await page.route("https://taskmaster.invalid/", r => r.fulfill({contentType:"text/html",body:html.replace("__TM_HOST__", JSON.stringify({active:"cloud",hosts}))}));
  await page.goto("https://taskmaster.invalid/");
  await expect(page.getByRole("button",{name:"Chat with Helper"})).toBeVisible();
  await expect(page.locator(".ph-row .ph-face[data-shape]")).toHaveCount(2);
  await expect(page.getByText("Retired task")).toHaveCount(0);
  await expect(page.getByText("old-project")).toHaveCount(0);
  await page.getByRole("button", {name:/Inbox$/}).click();
  await expect(page.getByRole("region", {name:"T3 Code"})).toContainText("connected and tools verified");
  await page.getByRole("button", {name:"Bots", exact:true}).click();
  // A swipe brings the next bot to the front, and Talk is then for that bot.
  const stage = (await page.locator(".ph-stage").boundingBox())!;
  await page.mouse.move(stage.x + 260, stage.y + 120);
  await page.mouse.down();
  await page.mouse.move(stage.x + 90, stage.y + 124, {steps:5});
  await page.mouse.up();
  await expect(page.locator(".ph-front-name")).toContainText("Helper");
  await page.getByRole("button", {name:"Talk", exact:true}).click();
  await expect.poll(() => actions.includes("voice:helper")).toBeTruthy();
  await expect(page.getByRole("button", {name:/PersonaPlex/})).toHaveCount(0);
  expect(await page.evaluate(() => document.body.scrollWidth <= innerWidth)).toBeTruthy();
  await page.getByRole("button",{name:"Connections · Laptop"}).click();
  await page.getByRole("switch", {name:/PersonaPlex fast start/}).click();
  await expect.poll(() => actions.filter(a => a === "prepareVoice:").length).toBe(1);
  await page.getByRole("button",{name:/^Laptop ?Direct$/}).click();
  await expect.poll(() => actions.includes("switch:direct")).toBeTruthy();
  expect(errors).toEqual([]);
});

test("shared bottom sheets drag and dismiss with springs and reduced motion", async ({ page }) => {
  const origin = process.env.CLOUD_TEST_ORIGIN || "https://sheets.test";
  await serveBuild(page, origin);
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "no-preference" });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.addInitScript(() => {
    try {
      localStorage.setItem(
        "taskmaster.cloud.v1",
        JSON.stringify({
          id: "tm-fixture",
          name: "Laptop",
          role: "laptop",
          supabaseUrl: "https://fixture.supabase.co",
          supabaseAnonKey: "sb_publishable_test",
          supabaseMachineId: "tm-fixture",
          supabasePhoneToken: "phone-session",
          tier: "relay",
          online: false,
        }),
      );
    } catch {
      /* the app frame has the origin storage */
    }
  });
  const now = new Date().toISOString();
  await page.route("https://fixture.supabase.co/**", (route) => {
    if (new URL(route.request().url()).pathname.endsWith("/token"))
      return route.fulfill({
        json: { access_token: "phone-session", refresh_token: "refresh", expires_in: 3600 },
        headers: { "access-control-allow-origin": "*" },
      });
    return route.fulfill({
      json: [
        {
          name: "Laptop",
          project: "/work",
          online: true,
          current: true,
          last_seen_at: now,
          tm_computer_state: [{ updated_at: now, sessions_json: [] }],
          tm_cloud_state: [
            {
              namespace: "bots",
              updated_at: now,
              bots: [{ id: "taskmaster-pa", name: "Taskmaster", tagline: "Your main assistant" }],
            },
          ],
        },
      ],
      headers: { "access-control-allow-origin": "*" },
    });
  });
  await page.goto(origin + "/");
  await page.getByRole("button", { name: "Talk", exact: true }).click();
  const sheet = page.locator(".task-voice");
  await expect(sheet).toBeVisible();
  await expect(sheet.locator(".sheet-grip")).toBeVisible();
  await page.waitForTimeout(420);
  const rest = (await sheet.boundingBox())!;
  const grip = (await sheet.locator(".sheet-grip").boundingBox())!;
  const grabX = grip.x + grip.width / 2;
  const grabY = grip.y + grip.height / 2;

  // Partial drag follows 1:1, dims the scrim with it, then springs back.
  await page.mouse.move(grabX, grabY);
  await page.mouse.down();
  await page.mouse.move(grabX, grabY + 72, { steps: 8 });
  const mid = (await sheet.boundingBox())!;
  expect(mid.y - rest.y).toBeGreaterThan(55);
  expect(mid.y - rest.y).toBeLessThan(90);
  const veil = page.locator(".cloud-veil");
  const alpha = await veil.evaluate((el) => {
    const m = getComputedStyle(el).backgroundColor.match(/[\d.]+/g) ?? [];
    return Number(m[3] ?? 1);
  });
  expect(alpha).toBeGreaterThan(0.05);
  expect(alpha).toBeLessThan(0.5);
  await page.waitForTimeout(160);
  await page.mouse.up();
  await expect.poll(async () => (await sheet.boundingBox())!.y - rest.y, { timeout: 1500 }).toBeLessThan(1);
  await expect(sheet).toBeVisible();

  // Pulling up past rest rubber-bands instead of moving 1:1.
  await page.mouse.move(grabX, grabY);
  await page.mouse.down();
  await page.mouse.move(grabX, grabY - 90, { steps: 10 });
  const pulled = (await sheet.boundingBox())!;
  expect(pulled.y - rest.y).toBeLessThan(-8);
  expect(pulled.y - rest.y).toBeGreaterThan(-60);
  await page.waitForTimeout(160);
  await page.mouse.up();
  await expect.poll(async () => Math.abs((await sheet.boundingBox())!.y - rest.y), { timeout: 1500 }).toBeLessThan(1);

  // Drag past the dismiss threshold and release: the sheet leaves.
  await page.mouse.move(grabX, grabY);
  await page.mouse.down();
  await page.mouse.move(grabX, grabY + rest.height * 0.5, { steps: 12 });
  await page.waitForTimeout(160);
  await page.mouse.up();
  await expect(sheet).toHaveCount(0, { timeout: 2000 });

  // Reduced motion: same drag closes at once without a spring.
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
  await page.getByRole("button", { name: "Talk", exact: true }).click();
  await expect(sheet).toBeVisible();
  const rest2 = (await sheet.boundingBox())!;
  const grip2 = (await sheet.locator(".sheet-grip").boundingBox())!;
  expect(await sheet.evaluate((el) => getComputedStyle(el).animationName)).toBe("none");
  await page.mouse.move(grip2.x + grip2.width / 2, grip2.y + grip2.height / 2);
  await page.mouse.down();
  await page.mouse.move(grip2.x + grip2.width / 2, grip2.y + grip2.height / 2 + rest2.height * 0.5, { steps: 4 });
  await page.mouse.up();
  await expect(sheet).toHaveCount(0, { timeout: 250 });
});

test("embedded direct watch pauses streaming during help and sends a scoped intervention click", async ({page}) => {
  const { readFileSync } = await import("node:fs");
  const { html } = JSON.parse(readFileSync(resolve("../mobile/phone-shell.json"), "utf8"));
  const hosts = [{id:"direct", name:"Laptop", direct:true}];
  await page.addInitScript(() => {
    window.ReactNativeWebView = { postMessage(raw) {
      const {action, args, id} = JSON.parse(raw);
      if (action === "watchDesktop" || action === "stopDesktop") {
        document.body.dataset.stream = action;
      }
      if (action === "resumeComputerSession") document.body.dataset.resume = JSON.stringify(args);
      if (!id) return;
      const values: Record<string, unknown> = {
        cloudWorkspace: { name:"Laptop", online:true, current:true,
          bots:[{id:"taskmaster-pa", name:"Taskmaster"}],
          sessions:document.body.dataset.resume ? [] : [{id:"s1", bot_id:"taskmaster-pa", task:"Open settings", status:"needs_human",
            created_at:1, handoff:{id:"step1",category:"blocked",reason:"Select a window"}}] },
        getDexterStatus: { installed:true, running:true },
        captureComputerScreen: {direct:true, mime:"image/png", hash:"one",
          data:"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="},
      };
      if (action === "typeDuringHandoff") document.body.dataset.typed = args[3];
      if (action === "clickDuringHandoff") document.body.dataset.click = JSON.stringify(args);
      queueMicrotask(() => window.tmReceive?.({id, value:values[action]}));
    }};
  });
  await page.route("https://taskmaster.invalid/", r => r.fulfill({contentType:"text/html",
    body:html.replace("__TM_HOST__", JSON.stringify({active:"direct",hosts}))}));
  await page.goto("https://taskmaster.invalid/");
  await page.getByRole("button",{name:"Chat with Taskmaster"}).click();
  await page.getByLabel("Watch desktop").click();
  await expect(page.getByText("Dexter running")).toBeVisible();
  await expect(page.getByLabel(/Live stream/)).toHaveCount(0);
  await page.getByText("Send one click").click();
  await page.getByAltText("Computer desktop").click();
  const args = JSON.parse(await page.locator("body").getAttribute("data-click") || "[]");
  expect(args.slice(0,3)).toEqual(["s1","step1",expect.stringMatching(/^[a-f0-9]{32}$/)]);
  await page.getByRole("button", {name:"Scroll down"}).click();
  await expect(page.locator("body")).toHaveAttribute("data-click", /"down"/);
  await page.getByLabel("Type on computer").fill("test note");
  await page.getByRole("button", {name:"Type",exact:true}).click();
  await expect(page.locator("body")).toHaveAttribute("data-typed", "test note");
  await page.getByRole("complementary").getByText("Return control to bot").click();
  await expect(page.locator("body")).toHaveAttribute("data-resume", JSON.stringify(["s1",null,"step1"]));
  await page.getByLabel("All bots").click();
  await page.getByRole("button",{name:"Chat with Taskmaster"}).click();
  await page.getByLabel("Watch desktop").click();
  await page.getByLabel(/Live stream/).check();
  await expect(page.locator("body")).toHaveAttribute("data-stream","watchDesktop");
  await page.getByText("Close screen").click();
  await expect(page.locator("body")).toHaveAttribute("data-stream","stopDesktop");
});

test("embedded phone opens the exact owning conversation from a computer session", async ({ page }) => {
  const { readFileSync } = await import("node:fs");
  const { html } = JSON.parse(readFileSync(resolve("../mobile/phone-shell.json"), "utf8"));
  const hosts = [{ id: "direct", name: "Laptop", direct: true }];
  let sessions: Array<Record<string, unknown>> = [
    { id: "newer-1", bot_id: "helper", bot_name: "Helper", task: "Newer active task", status: "running", created_at: 30 },
  ];
  const bots = [
    { id: "taskmaster-pa", name: "Taskmaster" },
    { id: "helper", name: "Helper" },
  ];
  await page.exposeFunction("fromPhone", async (raw: string) => {
    const { id, action } = JSON.parse(raw);
    if (action === "cloudWorkspace") {
      await page.evaluate(({ id, sessions, bots }) => window.tmReceive?.({ id, value: {
        name: "Laptop", online: true, current: true, synced: Date.now(), seen: Date.now(),
        sessions, bots,
      } }), { id, sessions, bots });
    } else if (action === "getT3CodeStatus") {
      await page.evaluate(id => window.tmReceive?.({ id, value: { mcp_reachable: false, discovered_tools: [] } }), id);
    }
  });
  await page.addInitScript(() => {
    window.ReactNativeWebView = {
      postMessage: (window as unknown as { fromPhone: (m: string) => void }).fromPhone,
    };
  });
  const host = JSON.stringify({
    active: "direct",
    hosts,
    open: { bot: "helper", session: "older-2", nonce: 1 },
  });
  await page.route("https://taskmaster.invalid/", r =>
    r.fulfill({ contentType: "text/html", body: html.replace("__TM_HOST__", host) }));
  await page.goto("https://taskmaster.invalid/");
  // The exact session isn't synced yet: keep it pinned instead of falling back
  // to the bot's newer running task.
  await expect(page.getByText("Opening conversation…")).toBeVisible();
  await expect(page.getByText("Newer active task")).toHaveCount(0);
  sessions = [
    ...sessions,
    {
      id: "older-2", bot_id: "helper", bot_name: "Helper", task: "Exact older task",
      status: "done", final_reply: "Exact reply for the older session.", created_at: 20,
    },
  ];
  await again(page);
  await expect(page.getByText("Exact older task")).toBeVisible();
  await expect(page.getByText("Exact reply for the older session.")).toBeVisible();
  await expect(page.getByText("Newer active task")).toHaveCount(0);
  await page.evaluate(() => window.tmOpenSession?.({ bot: "helper", session: "newer-1", nonce: 2 }));
  await expect(page.getByText("Newer active task")).toBeVisible();
  await expect(page.getByText("Exact older task")).toHaveCount(0);
});

test("embedded chat preserves a failed draft and recovers on retry", async ({ page }) => {
  const { readFileSync } = await import("node:fs");
  const { html } = JSON.parse(readFileSync(resolve("../mobile/phone-shell.json"), "utf8"));
  const hosts = [{ id: "cloud", name: "Laptop", cloud: true }];
  let starts = 0;
  await page.exposeFunction("fromPhone", async (raw: string) => {
    const { id, action, args } = JSON.parse(raw);
    if (action === "cloudWorkspace") {
      await page.evaluate(id => window.tmReceive?.({ id, value: {
        name: "Laptop", online: true, current: true, synced: Date.now(), seen: Date.now(),
        sessions: [], bots: [{ id: "taskmaster-pa", name: "Taskmaster" }, { id: "tester", name: "Scout" }],
      } }), id);
    } else if (action === "startComputerSession") {
      starts++;
      if (starts === 1) {
        await page.evaluate(id => window.tmReceive?.({ id, error: "Machine went offline." }), id);
      } else {
        await page.evaluate(({ id, task }) => window.tmReceive?.({ id, value: {
          id: "retry-1", bot_id: "tester", bot_name: "Scout", task,
          status: "running", created_at: Date.now() / 1000,
        } }), { id, task: args[0].task });
      }
    } else if (action === "getT3CodeStatus") {
      await page.evaluate(id => window.tmReceive?.({ id, value: { mcp_reachable: false, discovered_tools: [] } }), id);
    }
  });
  await page.addInitScript(() => {
    window.ReactNativeWebView = {
      postMessage: (window as unknown as { fromPhone: (m: string) => void }).fromPhone,
    };
  });
  await page.route("https://taskmaster.invalid/", r => r.fulfill({
    contentType: "text/html",
    body: html.replace("__TM_HOST__", JSON.stringify({ active: "cloud", hosts })),
  }));
  await page.goto("https://taskmaster.invalid/");
  await page.getByRole("button", { name: "Chat with Scout" }).click();
  await page.getByLabel("Task", { exact: true }).fill("Retry me");
  await page.getByLabel("Send task").click();
  await expect(page.getByText(/Your words are back below/)).toBeVisible();
  await expect(page.getByLabel("Task", { exact: true })).toHaveValue("Retry me");
  await page.getByLabel("Send task").click();
  await expect(page.getByLabel("Task", { exact: true })).toHaveCount(0);
  await expect(page.getByLabel("Guidance", { exact: true })).toHaveValue("");
  await expect(page.getByText("Retry me").first()).toBeVisible();
  expect(starts).toBe(2);
});

test("cloud chat shares handoff options, secret notice, blocked return and resets stale input", async ({ page }) => {
  test.setTimeout(35000);
  const origin = process.env.CLOUD_TEST_ORIGIN || "https://handoff.test";
  await serveBuild(page, origin);
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 360, height: 780 });
  await page.addInitScript(() => {
    try {
      localStorage.setItem("taskmaster.cloud.v1", JSON.stringify({
        id: "tm-fixture", name: "Laptop", role: "laptop",
        supabaseUrl: "https://fixture.supabase.co", supabaseAnonKey: "sb_publishable_test",
        supabaseMachineId: "tm-fixture", supabasePhoneToken: "phone-session",
        tier: "relay", online: false,
      }));
    } catch { /* the app frame has the origin storage */ }
  });
  const now = new Date().toISOString();
  const wait = (handoff: Record<string, unknown>) => ({
    id: "wait-1", bot_id: "tester", bot_name: "Scout", task: "Renew the domain",
    status: "needs_human", created_at: Date.now() / 1000 - 60, handoff,
  });
  let sessions = [
    wait({ id: "ho-a", category: "clarification", reason: "Question A", instructions: "Reply below" }),
    { id: "done-1", bot_id: "tester", bot_name: "Scout", task: "Old task", status: "done", created_at: 1, final_reply: "Done." },
  ];
  let serial = 0;
  const commands = new Map<string, Record<string, unknown>>();
  const captured: Array<{ kind: string; payload: Record<string, unknown> }> = [];
  await page.route("https://fixture.supabase.co/**", (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname.split("/").pop();
    const json = (body: unknown) => route.fulfill({
      json: body, headers: { "access-control-allow-origin": "*" },
    });
    if (path === "token")
      return json({ access_token: "phone-session", refresh_token: "refresh", expires_in: 3600 });
    if (path === "tm_commands" && req.method() === "POST") {
      const body = req.postDataJSON() as { kind: string; payload_json: Record<string, unknown> };
      captured.push({ kind: body.kind, payload: body.payload_json });
      const id = `cmd-${++serial}`;
      commands.set(id, { status: "done", result_json: { id: "done-update" } });
      return json([{ id }]);
    }
    if (path === "tm_commands") {
      const id = new URL(req.url()).searchParams.get("id")?.replace(/^eq\./, "") || "";
      return json([commands.get(id) ?? { status: "done", result_json: {} }]);
    }
    if (path === "tm_machines") {
      return json([{
        name: "Laptop", project: "/work", online: true, current: true, last_seen_at: now,
        tm_computer_state: [{ updated_at: now, sessions_json: sessions }],
        tm_cloud_state: [{ namespace: "bots", updated_at: now,
          bots: [{ id: "taskmaster-pa", name: "Taskmaster" }, { id: "tester", name: "Scout" }] }],
      }]);
    }
    return json([]);
  });
  await page.goto(origin + "/");
  await page.getByRole("button", { name: "Chat with Scout" }).click();
  const reply = page.getByLabel("Reply", { exact: true });
  await expect(reply).toBeVisible();
  await reply.fill("stale draft");
  // A new handoff replaces the old one: the stale reply clears.
  sessions = [
    wait({ id: "ho-b", category: "clarification", reason: "Question B", instructions: "Reply below" }),
    sessions[1]!,
  ];
  await again(page);
  await expect(page.getByText("Question B")).toBeVisible();
  await expect(page.getByLabel("Reply", { exact: true })).toHaveValue("");

  // Options are scoped to the current handoff id; no free-text reply is shown.
  sessions = [
    wait({ id: "ho-c", category: "confirmation", reason: "Pick one", instructions: "Choose below", options: ["Alpha", "Beta"] }),
    sessions[1]!,
  ];
  await again(page);
  await expect(page.getByRole("button", { name: "Alpha" })).toBeVisible();
  await expect(page.getByLabel("Reply", { exact: true })).toHaveCount(0);
  await page.getByRole("button", { name: "Alpha" }).click();
  await expect.poll(() => captured.some(c => c.kind === "computer.resume")).toBe(true);
  const optionCall = captured.find(c => c.kind === "computer.resume");
  expect(optionCall?.payload).toMatchObject({ session_id: "wait-1", handoff_id: "ho-c", note: "Alpha" });

  // Secret prompts never offer relay replies or desktop control.
  sessions = [
    wait({ id: "ho-secret", category: "secret", reason: "Account password", instructions: "Enter it on the computer." }),
    sessions[1]!,
  ];
  await again(page);
  await expect(page.getByText("Enter secrets on your computer. They never pass through the relay.")).toBeVisible();
  await expect(page.getByLabel("Reply", { exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Return control to bot" })).toHaveCount(0);
  await expect(page.getByLabel("Watch desktop")).toBeDisabled();
  await expect(page.getByLabel("Task", { exact: true })).toBeDisabled();
  await expect(page.getByLabel("Send task")).toHaveCount(0);
  await expect(page.getByLabel("Talk to Scout")).toBeDisabled();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);

  // Blocked steps without options return control with the matching handoff id.
  sessions = [
    wait({ id: "ho-block", category: "blocked", reason: "You have desktop control", instructions: "Make changes, then return control." }),
    sessions[1]!,
  ];
  await again(page);
  await page.getByRole("button", { name: "Return control to bot" }).click();
  await expect.poll(() => captured.filter(c => c.kind === "computer.resume").length).toBe(2);
  const returnCall = captured.filter(c => c.kind === "computer.resume").at(-1);
  expect(returnCall?.payload).toMatchObject({ session_id: "wait-1", handoff_id: "ho-block" });
  expect(returnCall?.payload.note).toBeUndefined();
});

const fs = require("node:fs"),
  { spawn } = require("node:child_process");
const { chromium } = require(process.cwd() + "/web/node_modules/playwright");
const config = process.env.HOME + "/.taskmaster/supabase.json";
const cfg = JSON.parse(fs.readFileSync(config));
const html = JSON.parse(fs.readFileSync("mobile/phone-shell.json")).html;
const build = require("node:child_process").execFileSync(
  "cargo",
  [
    "test",
    "--no-run",
    "--locked",
    "--offline",
    "-p",
    "tm-daemon",
    "--lib",
    "--message-format=json",
  ],
  {
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
    env: {
      ...process.env,
      CARGO_INCREMENTAL: "0",
      CARGO_PROFILE_TEST_DEBUG: "0",
    },
  },
);
const test = build
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line))
  .find(
    (event) => event.executable && event.target.name === "tm_daemon",
  )?.executable;
if (!test) throw Error("Daemon test binary unavailable");
(async () => {
  const browser = await chromium.launch({
    executablePath: process.env.CHROME_PATH || "/usr/bin/google-chrome",
    args: [
      "--use-fake-device-for-media-stream",
      "--use-fake-ui-for-media-stream",
      "--mute-audio",
      "--disable-gpu",
    ],
  });
  let child;
  try {
    const page = await browser.newPage({
      viewport: { width: 390, height: 835 },
      reducedMotion: "reduce",
    });
    let replies = 0,
      outgoing = 0;
    page.on("websocket", (ws) => {
      ws.on("framereceived", (m) => {
        if (String(m.payload).includes("speaker")) replies++;
      });
      ws.on("framesent", (m) => {
        if (String(m.payload).includes("mic")) outgoing++;
      });
    });
    await page.exposeFunction("fromPhone", async (raw) => {
      const { id, action, args } = JSON.parse(raw);
      const reply = (value) =>
        page.evaluate(({ id, value }) => window.tmReceive({ id, value }), {
          id,
          value,
        });
      if (action === "cloudWorkspace")
        return reply({
          name: "Laptop",
          online: true,
          current: true,
          sessions: [],
          bots: [{ id: "taskmaster-pa", name: "Taskmaster" }],
        });
      if (action !== "cloudVoiceOffer") return;
      console.log("Offer received");
      child = spawn(test, ["relay_audio_smoke", "--ignored", "--nocapture"], {
        env: {
          ...process.env,
          TM_TEST_RELAY_CONFIG: config,
          TM_TEST_VOICE_PUBLIC: args[0],
        },
      });
      require("node:readline")
        .createInterface({ input: child.stdout })
        .on("line", (l) => {
          if (l.startsWith("VOICE_ANSWER=")) {
            console.log("Relay joined");
            reply({
              ...JSON.parse(l.slice(13)),
              endpoint:
                cfg.url.replace("https:", "wss:") +
                "/realtime/v1/websocket?apikey=" +
                encodeURIComponent(cfg.publishable_key) +
                "&vsn=1.0.0",
            });
          }
        });
    });
    await page.addInitScript(() => {
      window.ReactNativeWebView = { postMessage: (m) => window.fromPhone(m) };
    });
    await page.route("https://taskmaster.invalid/", (r) =>
      r.fulfill({
        contentType: "text/html",
        body: html.replace(
          "__TM_HOST__",
          JSON.stringify({
            active: "cloud",
            hosts: [{ id: "cloud", name: "Laptop", cloud: true }],
          }),
        ),
      }),
    );
    await page.goto("https://taskmaster.invalid/");
    await page.getByRole("button", {name: "More", exact:true}).click();
    await page
      .getByRole("button", { name: /PersonaPlex/ })
      .click({ timeout: 8000 });
    await page
      .getByText("Listening · Speak anytime")
      .waitFor({ timeout: 36000 });
    await page.waitForTimeout(5000);
    console.log("audio events", outgoing, replies);
    await page
      .getByRole("button", { name: "End call" })
      .click({ timeout: 2000 });
    if (replies < 30 || outgoing < 30) throw Error("audio too short");
    await page.waitForTimeout(1200);
  } finally {
    child?.kill();
    await browser.close();
  }
})().catch((e) => {
  console.error(e.message.slice(0, 200));
  process.exitCode = 1;
});

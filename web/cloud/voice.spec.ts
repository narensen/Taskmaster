import { expect, test } from "@playwright/test";
import { existsSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { extname, resolve } from "node:path";

/** 16-bit mono sound with the pitch of a voice in two short words, and quiet around them. */
function wav(seconds: number, voiced: (t: number) => boolean, rate = 16000) {
  const n = Math.round(seconds * rate);
  const out = Buffer.alloc(44 + n * 2);
  out.write("RIFF", 0); out.writeUInt32LE(36 + n * 2, 4); out.write("WAVEfmt ", 8); out.writeUInt32LE(16, 16);
  out.writeUInt16LE(1, 20); out.writeUInt16LE(1, 22); out.writeUInt32LE(rate, 24); out.writeUInt32LE(rate * 2, 28);
  out.writeUInt16LE(2, 32); out.writeUInt16LE(16, 34); out.write("data", 36); out.writeUInt32LE(n * 2, 40);
  let phase = 0;
  for (let i = 0; i < n; i++) {
    const t = i / rate;
    let v = Math.sin(i * 12.9898) * 0.0006;
    if (voiced(t)) {
      // The tone moves and swells as speech does. A steady one is taken for a machine and filtered out.
      phase += (2 * Math.PI * (135 + 35 * Math.sin(t * 7))) / rate;
      const swell = 0.35 + 0.65 * Math.abs(Math.sin(t * 13));
      for (let h = 1; h < 14; h++) v += (Math.sin(phase * h) * 0.22 * swell) / h;
    }
    out.writeInt16LE(Math.max(-32767, Math.min(32767, Math.round(v * 32767))), 44 + i * 2);
  }
  return out;
}
const spoken = wav(3.5, (t) => (t > 0.6 && t < 1.3) || (t > 1.45 && t < 2.1));

test.use({
  launchOptions: {
    executablePath: process.env.TASKMASTER_CHROME || "/usr/bin/google-chrome",
    args: ["--autoplay-policy=no-user-gesture-required"],
  },
});

test("voice mode is heard and answered by the computer, and then listens again", async ({ page }) => {
  // A real server: the microphone's code is loaded past the test's own routes. It sends the rules the real site sends.
  const csp = JSON.parse(readFileSync(resolve("cloud/vercel.json"), "utf8")).headers[0].headers[0].value as string;
  const site = createServer((req, res) => {
    const file = resolve("cloud/dist", new URL(req.url!, "http://x").pathname.slice(1) || "index.html");
    if (!existsSync(file)) return void res.writeHead(404).end();
    res.writeHead(200, { "content-security-policy": csp, "content-type": { ".js": "text/javascript", ".css": "text/css", ".html": "text/html" }[extname(file)] ?? "application/octet-stream" }).end(readFileSync(file));
  });
  await new Promise<void>((ok) => site.listen(0, "127.0.0.1", ok));
  const origin = `http://127.0.0.1:${(site.address() as AddressInfo).port}`;
  // The microphone hears the two words once, and quiet each time after that. Everything behind it is the real thing.
  await page.addInitScript((sound) => {
    let said = false;
    navigator.mediaDevices.getUserMedia = async () => {
      const ctx = new AudioContext();
      const out = ctx.createMediaStreamDestination();
      if (!said) {
        const node = ctx.createBufferSource();
        node.buffer = await ctx.decodeAudioData(Uint8Array.from(atob(sound), (c) => c.charCodeAt(0)).buffer);
        node.connect(out);
        node.start();
      }
      said = true;
      return out.stream;
    };
  }, spoken.toString("base64"));
  const answers = new Map<string, unknown>();
  const asked: { kind: string; payload: Record<string, string> }[] = [];
  await page.route("https://fixture.supabase.co/**", (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname.split("/").pop();
    const json = (body: unknown) => route.fulfill({ json: body, headers: { "access-control-allow-origin": "*" } });
    if (path === "token") return json({ access_token: "phone-session", refresh_token: "refresh", expires_in: 3600 });
    if (path === "claim_phone_pairing") return json({ ok: true });
    if (path === "tm_machines") {
      const at = new Date().toISOString();
      return json([{ name: "Laptop", project: "/work", online: true, last_seen_at: at, tm_computer_state: [{ updated_at: at, sessions_json: [] }], tm_cloud_state: [{ namespace: "bots", updated_at: at, bots: [{ id: "taskmaster-pa", name: "Taskmaster", tagline: "" }] }] }]);
    }
    if (path === "tm_commands" && req.method() === "POST") {
      const { kind, payload_json } = req.postDataJSON();
      const id = `c${asked.push({ kind, payload: payload_json })}`;
      answers.set(id, kind === "voice.transcribe" ? { text: "How are you today?" } : kind === "voice.conversation" ? { answer: "All is well here." } : kind === "voice.speak" ? { wav_base64: wav(0.5, () => true).toString("base64"), engine: "kokoro-onnx" } : {});
      return json([{ id }]);
    }
    if (path === "tm_commands") {
      const id = new URL(req.url()).searchParams.get("id")?.replace(/^eq\./, "") ?? "";
      return json([{ status: "done", result_json: answers.get(id) ?? {} }]);
    }
    return json([]);
  });
  const pair = Buffer.from(JSON.stringify({ url: "https://fixture.supabase.co", anonKey: "sb_publishable_test", machineId: "tm-fixture", machineName: "Laptop", email: "phone@example.invalid", password: "private-pass", code: "one-time" })).toString("base64url");
  await page.goto(`${origin}/#pair=${pair}`);
  await page.getByText("Connect this phone").click();
  await page.getByRole("button", { name: "Talk", exact: true }).click();
  const voice = page.getByRole("dialog", { name: "Voice mode" });
  await expect(voice.getByText("Your computer turns your speech into text.")).toBeVisible();
  await voice.getByText("Tap to speak").click();
  await expect(voice.getByText(/Listening · Tap when done/)).toBeVisible();
  await expect(voice.getByText("You · How are you today?")).toBeVisible({ timeout: 10_000 });
  await expect(voice.getByText("All is well here.")).toBeVisible();
  // It goes on by itself once the answer has been spoken.
  await expect.poll(() => asked.some((a) => a.kind === "voice.speak")).toBe(true);
  await expect(voice.getByText(/Listening · Tap when done/)).toBeVisible({ timeout: 6000 });

  const sent = asked.find((a) => a.kind === "voice.transcribe")!.payload;
  const sound = Buffer.from(sent.audio_base64!, "base64");
  expect(sound.toString("latin1", 0, 4)).toBe("RIFF");
  expect(sound.readUInt32LE(24)).toBe(16000);
  // The two words with a little room around them, not the quiet before and after.
  const seconds = (sound.length - 44) / 32000;
  expect(seconds).toBeGreaterThan(1.4);
  expect(seconds).toBeLessThan(2.8);

  await voice.getByText("Close").click();
  await expect(voice).toHaveCount(0);
  site.close();
});

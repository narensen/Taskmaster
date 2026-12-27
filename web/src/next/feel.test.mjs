import assert from "node:assert/strict";
import path from "node:path";
import { after, before, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

const WEB_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
let server;
let follow;
let files;
let gate;
let voice;
let routing;
let words;
before(async () => {
  server = await createServer({ root: WEB_ROOT, server: { middlewareMode: true, hmr: false }, appType: "custom", logLevel: "error" });
  follow = await server.ssrLoadModule("/src/next/room/follow.ts");
  files = await server.ssrLoadModule("/src/next/ui/files.ts");
  gate = await server.ssrLoadModule("/src/voiceGate.ts");
  voice = await server.ssrLoadModule("/src/voice.ts");
  words = await server.ssrLoadModule("/src/voiceWords.ts");
  routing = await server.ssrLoadModule("/src/voiceRouting.ts");
});
after(() => server?.close());

describe("following a growing reply", () => {
  it("lets go for the person and not for text that got shorter", () => {
    const { nextFollow } = follow;
    assert.equal(nextFollow(true, { up: true, down: false, left: 10, byHand: true }), false);
    assert.equal(nextFollow(true, { up: true, down: false, left: 300, byHand: false }), true);
    assert.equal(nextFollow(true, { up: true, down: false, left: 0, byHand: true }), true);
    assert.equal(nextFollow(false, { up: true, down: false, left: 10, byHand: true }), false);
    assert.equal(nextFollow(false, { up: false, down: true, left: 200, byHand: true }), false);
    assert.equal(nextFollow(false, { up: false, down: true, left: 12, byHand: true }), true);
  });
  it("glides to the end without passing it", () => {
    let left = 300;
    let last = Infinity;
    let frames = 0;
    while (left > 0.5) {
      const by = follow.glide(left, 1 / 60);
      assert.ok(by > 0 && by <= left && by <= last);
      last = by;
      left -= by;
      frames++;
    }
    assert.ok(frames < 60, `${frames} frames`);
  });
});

describe("choosing files", () => {
  const e = (name, modified, size = 1, dir = false) => ({ name, path: `/${name}`, dir, size, modified });
  it("puts folders first, then the newest files", () => {
    const all = [e("b2.txt", 5), e("z", 9, 0, true), e("b10.txt", 7, 40), e("A", 1, 0, true)];
    const names = (q, sort) => { const r = files.arrange(all, q, sort); return [...r.folders, ...r.files].map((x) => x.name); };
    assert.deepEqual(names("", "new"), ["A", "z", "b10.txt", "b2.txt"]);
    assert.deepEqual(names("", "name"), ["A", "z", "b2.txt", "b10.txt"]);
    assert.deepEqual(names("B1", "size"), ["b10.txt"]);
  });
  it("names the way to a folder, sizes and kinds", () => {
    assert.deepEqual(files.crumbs("/home/a/x/y", "/home/a"), [{ name: "Home", path: "/home/a" }, { name: "x", path: "/home/a/x" }, { name: "y", path: "/home/a/x/y" }]);
    assert.deepEqual(files.crumbs("/home/ab", "/home/a").map((c) => c.path), ["/", "/home", "/home/ab"]);
    assert.deepEqual([12, 1500, 999_999, 25_000_000].map(files.sizeText), ["12 B", "1.5 kB", "1 MB", "25 MB"]);
    assert.equal(files.extOf(".bashrc"), "");
    assert.equal(files.kindOf("Trip.JPG"), "picture");
  });
});

describe("telling a voice from the room", () => {
  const RATE = 48_000;
  let seed = 7;
  const noise = () => { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return seed / 0x3fffffff - 1; };
  const room = (seconds, level) => Float32Array.from({ length: seconds * RATE }, () => noise() * level);
  /** A pitch with its overtones, on and off like syllables. */
  const speak = (into, from, seconds, level) => {
    for (let i = 0; i < seconds * RATE; i++) {
      const t = i / RATE;
      const beat = Math.max(0, Math.sin(2 * Math.PI * 2.5 * t)) ** 0.5;
      let s = 0;
      for (let h = 1; h <= 8; h++) s += Math.sin(2 * Math.PI * 130 * h * t) / h;
      into[from * RATE + i] += s * beat * level;
    }
    return into;
  };
  const feed = (g, sound) => { for (let i = 0; i < sound.length; i += 1024) g.push(sound.subarray(i, i + 1024)); return g; };

  it("hears nobody in noise, however loud", () => {
    for (const level of [0.002, 0.02, 0.2]) assert.equal(feed(new gate.SpeechGate(RATE), room(5, level)).heard, false, `level ${level}`);
  });
  it("finds where someone began and stopped", () => {
    const g = feed(new gate.SpeechGate(RATE), speak(room(5, 0.004), 2, 1.5, 0.08));
    assert.ok(g.heard);
    assert.ok(Math.abs(g.start / RATE - 2) < 0.2, `start ${g.start / RATE}`);
    assert.ok(Math.abs(g.end / RATE - 3.5) < 0.4, `end ${g.end / RATE}`);
    assert.ok(g.silenceMs > 1000);
  });
  it("knows its own words when they come back through the microphone", () => {
    assert.ok(voice.isOwnEcho("Oh.", "Oh, that is all I have."));
    assert.ok(voice.isOwnEcho("all", "Oh, that is all I have."));
    assert.ok(!voice.isOwnEcho("stop", "Oh, that is all I have."));
    assert.ok(!voice.isOwnEcho("", "Oh, that is all I have."));
  });
});

describe("someone talking over the bot", () => {
  const said = "I compared the three hotels you liked, and the one near the river is the best value. It has breakfast, a quiet courtyard, and it is a ten minute walk from the old town.";
  it("is told from the bot by the words", () => {
    // What the microphone really caught, as read by the engine on this computer.
    for (const own of ["", "One near the river is the best value. It has breakfast.", "is the best value. It has breakfast quite", "is the best value. It has breakfast, quiet cordial", "Best value. It has breakfast, a quiet courtyard."])
      assert.equal(words.personIn(own, said), 0, own);
    for (const person of ["Stop.", "Wait, what?", "The river is the best value. It has breakfast. Stop.", "is the best value. It has breakfast. Wait, what about parking?", "Which one is closest to the beach?"])
      assert.equal(words.personIn(person, said), 2, person);
    assert.ok(words.personIn("no the other", "It is a no from me") > 0);
  });
  it("is quoted without the bot's own words", () => {
    assert.equal(words.withoutOwnWords("is the best value. It has breakfast. No, I meant the other one.", said), "No, I meant the other one.");
    assert.equal(words.withoutOwnWords("What about the old one?", said), "What about the old one?");
    assert.equal(words.withoutOwnWords("Stop.", said), "Stop.");
  });
});

describe("reading aloud", () => {
  it("says what is written, without its marks", () => {
    const text = "## Done ✅\n\n- **Fixed** the `login_page` bug\n- See [the docs](https://x.y/z)\n1. Run `src/app/main.ts`\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```js\nfoo()\n```\nMore at https://www.example.com/a?x=1";
    assert.equal(routing.speakable(text), "Done. Fixed the login page bug. See the docs. Run main.ts. More at example.com.");
    assert.equal(routing.speakable("```js\nfoo()\n```"), "");
    assert.ok(routing.speakable("One sentence here. ".repeat(200)).length <= 1800);
  });
  it("starts with a short piece and loses no word", () => {
    const text = "I found three flights to Chennai for next Friday, and the cheapest one leaves at six in the morning. It costs 90 euros.";
    const pieces = routing.speechPieces(text);
    assert.equal(pieces[0], "I found three flights to Chennai for next Friday,");
    assert.equal(pieces.join(" "), text);
    assert.deepEqual(routing.speechPieces("Sure, I can do that."), ["Sure, I can do that."]);
    assert.deepEqual(routing.speechPieces("x".repeat(200)), ["x".repeat(200)]);
  });
});

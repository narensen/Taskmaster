import assert from "node:assert/strict";
import path from "node:path";
import { after, before, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

const WEB_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
let server;
let again;
before(async () => {
  server = await createServer({ root: WEB_ROOT, server: { middlewareMode: true, hmr: false }, appType: "custom", logLevel: "error" });
  again = await server.ssrLoadModule("/src/next/room/again.ts");
});
after(() => server?.close());

const turn = (id, task, over = {}) => ({ id, bot_id: "b", task, created_at: 0, parent_session_id: null, status: "done", origin: "user", step_count: 4, ...over });

describe("work that can be asked for again", () => {
  it("looks behind a yes for what was asked", () => {
    const first = turn("1", "Upload the newest ad to Instagram", { step_count: 0 });
    const yes = turn("2", "yes please", { parent_session_id: "1" });
    const go = turn("3", "Yes, do it with that caption", { parent_session_id: "2" });
    const all = [go, yes, first];
    assert.equal(again.askedFor(go, all), "Upload the newest ad to Instagram");
    assert.equal(again.askedFor(turn("4", "ok", { parent_session_id: "gone" }), all), null);
  });
  it("offers no repeat of a correction, and takes a first message as it is", () => {
    const first = turn("1", "The banner should be blue on the site, change it");
    const fix = turn("2", "dude the ratio needs to be 9:16", { parent_session_id: "1" });
    assert.equal(again.askedFor(fix, [fix, first]), null, "a guess could repeat the wrong work");
    assert.equal(again.askedFor(first, [first]), first.task);
  });
  it("is not offered for talk, unfinished work or what nobody asked", () => {
    for (const over of [{ step_count: 0 }, { status: "failed" }, { status: "running" }, { origin: "promise" }]) {
      const t = turn("1", "Upload the newest ad to Instagram", over);
      assert.equal(again.askedFor(t, [t]), null, JSON.stringify(over));
    }
    const routine = turn("1", "Send me the news of the day", { origin: "promise" });
    assert.equal(again.askedFor(turn("2", "yes", { parent_session_id: "1" }), [routine]), null);
  });
  it("writes the schedule the daemon reads", () => {
    assert.equal(again.cronOf("1-5", "09:05"), "5 9 * * 1-5");
    assert.equal(again.cronOf("*", "24:00"), null);
    assert.equal(again.DAYS.find((d) => d.label === "Every Sunday").value, "0");
    const at = (h, m) => new Date(2026, 0, 5, h, m).getTime() / 1000;
    assert.equal(again.usualTime(at(18, 52)), "18:45");
    assert.equal(again.usualTime(at(23, 55)), "00:00");
  });
  it("names a routine by its first words", () => {
    assert.equal(again.shortName("Post the ad\nwith a caption"), "Post the ad");
    assert.ok(again.shortName("word ".repeat(30)).length <= 49);
  });
});

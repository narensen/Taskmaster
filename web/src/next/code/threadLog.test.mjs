import assert from "node:assert/strict";
import { test } from "node:test";
import { byFile, parts, step, stretches, ThreadLog } from "./threadLog.ts";

const e = (n, turn, kind, more = {}) => ({ n, turn, kind, at: "", ...more });

test("words are put together once per drawing, and only the turn that grew is new", () => {
  const log = new ThreadLog();
  log.take({ from: 0, all: [e(0, 1, "person", { text: "a" }), e(1, 1, "end"), e(2, 2, "person", { text: "b" })] });
  log.settle();
  const [first, second] = log.turns;
  log.take({ set: e(3, 2, "text", { text: "" }) });
  for (const w of ["one ", "two ", "three"]) log.take({ add: 3, text: w });
  log.settle();
  assert.equal(log.turns[0], first);
  assert.notEqual(log.turns[1], second);
  assert.equal(log.turns[1].entries[1].text, "one two three");
});

test("after a lost connection what was scrolled up to stays", () => {
  const log = new ThreadLog();
  log.take({ from: 2, all: [e(2, 2, "person"), e(3, 2, "end")] });
  log.settle();
  log.older(0, [e(0, 1, "person"), e(1, 1, "end")]);
  assert.deepEqual(log.turns.map((t) => t.turn), [1, 2]);
  log.take({ from: 2, all: [e(2, 2, "person"), e(3, 2, "end"), e(4, 3, "person")] });
  log.settle();
  assert.deepEqual([log.from, log.turns.map((t) => t.turn)], [0, [1, 2, 3]]);
  // A gap cannot be closed, so the page starts anew.
  log.take({ from: 90, all: [e(90, 9, "person")] });
  log.settle();
  assert.deepEqual([log.from, log.turns.length], [90, 1]);
});

test("the answer is what was said after the last step", () => {
  const { steps, answer } = parts({ turn: 1, entries: [e(0, 1, "person"), e(1, 1, "text"), e(2, 1, "tool"), e(3, 1, "text"), e(4, 1, "end")] });
  assert.deepEqual([steps.map((s) => s.n), answer.map((s) => s.n)], [[1, 2], [3]]);
});

test("steps of different engines read alike", () => {
  const of = (name, input, diff) => { const s = step({ name, input, diff }, "/p"); return `${s.verb} ${s.what}`; };
  assert.equal(of("Bash", { command: "npm test" }), "Ran npm test");
  assert.equal(of("shell", { command: ["ls", "-l"] }), "Ran ls -l");
  assert.equal(of("shell", { command: "/bin/bash -lc 'npm test'" }), "Ran npm test");
  assert.equal(of("shell", "/bin/bash -lc 'python3 t.py'"), "Ran python3 t.py");
  assert.equal(of("edit", [{ kind: "update", path: "/p/a.ts" }]), "Edited a.ts");
  assert.equal(of("read_file", { target_file: "/p/a.ts" }), "Read a.ts");
  assert.equal(of("Read", { file_path: "/p/src/a.ts" }), "Read src/a.ts");
  assert.equal(of("str_replace", { path: "/p/a.ts" }), "Edited a.ts");
  assert.equal(of("Grep", { pattern: "foo", path: "/p" }), "Looked for foo");
  assert.equal(of("WebFetch", { url: "https://a.b" }), "Opened https://a.b");
});

test("a patch is split into its files", () => {
  const patch = "diff --git a/x y.ts b/x y.ts\n--- a/x y.ts\t\n+++ b/x y.ts\t\n@@ -1 +1 @@\n-a\n+b\ndiff --git a/gone b/gone\n--- a/gone\n+++ /dev/null\n@@ -1 +0,0 @@\n-diff --git no\n";
  assert.deepEqual([...byFile(patch).keys()], ["x y.ts", "gone"]);
});

test("a long thread with a fast answer stays cheap", () => {
  const log = new ThreadLog();
  const all = Array.from({ length: 5000 }, (_, n) => e(n, Math.floor(n / 25) + 1, n % 25 ? "tool" : "person"));
  log.take({ from: 0, all });
  log.settle();
  log.take({ set: e(5000, 201, "text", { text: "" }) });
  const began = performance.now();
  for (let frame = 0; frame < 600; frame++) {
    for (let i = 0; i < 20; i++) log.take({ add: 5000, text: "word " });
    log.settle();
  }
  const each = (performance.now() - began) / 600;
  assert.ok(each < 1, `a frame took ${each.toFixed(2)} ms`);
  assert.equal(log.turns.at(-1).entries[0].text.length, 600 * 20 * 5);
});

test("what is said in between stands where it was said, and a subagent under its step", () => {
  const turn = { turn: 1, entries: [
    e(0, 1, "person", { text: "do it" }), e(1, 1, "tool", { id: "a" }), e(2, 1, "tool", { id: "b", under: "a" }), e(3, 1, "text", { text: "sub", under: "a" }),
    e(4, 1, "person", { text: "use tabs", mid: true }), e(5, 1, "nothing", { mid: true }), e(6, 1, "steps", { steps: [] }), e(7, 1, "tool", { id: "c" }), e(8, 1, "text", { text: "done" }), e(9, 1, "end"), e(10, 1, "compacted"),
  ] };
  const p = parts(turn);
  assert.equal(p.person.text, "do it");
  assert.deepEqual(p.steps.map((x) => x.n), [1, 4, 7]);
  assert.deepEqual(stretches(p.steps).map((s) => s.map((x) => x.n)), [[1], [4], [7]]);
  assert.deepEqual(p.under.get("a").map((x) => x.n), [2, 3]);
  assert.deepEqual(p.answer.map((x) => x.n), [8]);
  assert.deepEqual([p.plan.n, p.notes.map((x) => x.n)], [6, [10]]);
  assert.equal(step({ name: "Task", input: { description: "Look at the tests" } }, "/x").what, "Look at the tests");
});

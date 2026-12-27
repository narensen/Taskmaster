import assert from "node:assert/strict";
import test from "node:test";
import { MUSINGS, stepWord, thoughtLine } from "./thoughtLine.ts";

test("the cloud shows the last whole sentence, never half of one", () => {
  assert.equal(thoughtLine(""), "");
  assert.equal(thoughtLine("I should look at the inv"), "");
  assert.equal(thoughtLine("The invoice is late. I should look at the inv"), "The invoice is late.");
  assert.equal(thoughtLine("**Checking the order**\n\nIt may"), "Checking the order");
  assert.equal(thoughtLine("See example.com/a.b for more. Then"), "See example.com/a.b for more.");
  assert.equal(thoughtLine("Fine so far.\n```js\nlet a = 1;\n"), "Fine so far.");
});

test("a long thought is cut at a word, and a cut beginning is left out", () => {
  const long = thoughtLine(`${"wordy ".repeat(60)}end. `);
  assert.ok(long.length <= 111 && long.endsWith("wordy…"), long);
  assert.equal(thoughtLine(`${"x".repeat(900)} tail. Next one is whole. `), "Next one is whole.");
});

test("a step gives its own word, and other text gives none", () => {
  assert.equal(stepWord("Reading example.com"), "Reading");
  assert.equal(stepWord("3 files saved"), "");
  assert.ok(MUSINGS.length > 8);
});

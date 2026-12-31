import assert from "node:assert/strict";
import { test } from "node:test";
import { placeOf, withNotes } from "./notes.ts";

const note = { id: "1", path: "src/a.ts", from: 3, to: 4, old: false, code: "let a = 1;\nlet b = 2;", text: " Why two? " };

test("a note goes along under its lines", () => {
  assert.equal(withNotes("Look again.", [note]), "Look again.\n\n`src/a.ts:3-4`\n> let a = 1;\n> let b = 2;\nWhy two?");
  assert.equal(withNotes("", [{ ...note, to: 3, old: true, code: "x" }]), "`src/a.ts:3` (as it was before)\n> x\nWhy two?");
  assert.equal(withNotes("As it is.", []), "As it is.");
});

test("a long piece of code is cut, and says so", () => {
  const code = Array.from({ length: 40 }, (_, i) => `l${i}`).join("\n");
  const out = withNotes("", [{ ...note, code }]);
  assert.match(out, /> l11\n> …\n/);
  assert.equal(placeOf(note), "src/a.ts:3-4");
});

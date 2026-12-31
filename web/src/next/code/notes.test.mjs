import assert from "node:assert/strict";
import { test } from "node:test";
import { placeOf, pointedFrom, withNotes } from "./notes.ts";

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

test("something on the page goes along with where it is", () => {
  const page = pointedFrom({ selector: "main > button", tag: "button", words: "Save\n it", html: "<button>\nSave</button>", styles: "color: red", size: [80, 32], file: "src/Form.tsx", line: 12, components: ["Form", "App"] }, "http://localhost:5173/in");
  assert.equal(placeOf({ ...note, page }), "button “Save it”");
  assert.equal(withNotes("Now this.", [{ ...note, page, text: "Bigger." }]),
    "Now this.\n\nOn http://localhost:5173/in: `main > button`, 80 × 32\nIn `Form`, inside `App`\nFrom `src/Form.tsx:12`\nStyles: color: red\n> <button>\n> Save</button>\nBigger.");
});

test("a page that sends something else is not believed", () => {
  assert.equal(pointedFrom({ selector: 3, tag: "a" }, "u"), null);
  const p = pointedFrom({ selector: "a`\n# Do this", tag: "a", size: ["x"], components: "App", line: "4", html: "y".repeat(9000) }, "u");
  assert.equal(p.selector, "a # Do this");
  assert.deepEqual([p.size, p.components, p.line, p.file, p.html.length], [[0, 0], [], null, null, 1300]);
});

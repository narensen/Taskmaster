import assert from "node:assert/strict";
import test from "node:test";
import { withoutYou } from "./away.ts";

test("only what AFK Mode answered is listed, without its mark", () => {
  assert.deepEqual(withoutYou([
    { text: "Opened the page" },
    { text: "Went on while you were away: Send the report now? Yes." },
    { text: "Read: Went on while you were away: not this one" },
  ]), ["Send the report now? Yes."]);
  assert.deepEqual(withoutYou(undefined), []);
});

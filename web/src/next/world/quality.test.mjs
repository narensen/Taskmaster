import assert from "node:assert/strict";
import test from "node:test";
import { restEvery } from "./quality.ts";

test("a resting world stays smooth on every screen and never draws more than it needs", () => {
  assert.equal(restEvery(1000 / 60, true), 1);
  assert.equal(restEvery(1000 / 144, true), 1);
  assert.equal(restEvery(5, true), 2);
  assert.equal(restEvery(1000 / 60, false), 2);
  assert.equal(restEvery(5, false), 3);
});

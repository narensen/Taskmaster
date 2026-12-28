import assert from "node:assert/strict";
import test from "node:test";
import { RefreshClock, restEvery } from "./quality.ts";

test("a resting world stays smooth on every screen and never draws more than it needs", () => {
  assert.equal(restEvery(1000 / 60, true), 1);
  assert.equal(restEvery(1000 / 144, true), 1);
  assert.equal(restEvery(5, true), 2);
  assert.equal(restEvery(1000 / 60, false), 2);
  assert.equal(restEvery(5, false), 3);
});

test("while something else has the graphics card, the world steps back and the page keeps its frames", () => {
  const clock = new RefreshClock();
  let now = 1000;
  const run = (gaps, times) => { for (let i = 0; i < times; i++) clock.at((now += gaps[i % gaps.length])); };
  run([5], 400);
  assert.equal(clock.late, false);
  assert.equal(restEvery(clock.refresh, true, clock.late), 2);
  // Every picture of the world takes 28 ms, for twenty seconds.
  run([28, 5, 5], 1500);
  assert.equal(clock.late, true);
  assert.ok(clock.refresh < 7, `the screen did not get slower, but it learned ${clock.refresh} ms`);
  assert.equal(restEvery(clock.refresh, true, clock.late), 4);
  // The card is free again.
  // The frames of a real screen come a little early or late.
  run([4, 6, 5, 7, 3, 5], 400);
  assert.equal(clock.late, false);
  assert.equal(restEvery(clock.refresh, true, clock.late), 2);
  // On an ordinary screen every second refresh stays free.
  assert.equal(restEvery(1000 / 60, true, true), 2);
});

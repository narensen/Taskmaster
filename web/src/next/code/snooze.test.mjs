import assert from "node:assert/strict";
import { test } from "node:test";
import { wakeTimes, wakeWords } from "./snoozeTimes.ts";

const names = (d) => wakeTimes(d).map((w) => w.label);

test("only times that make sense at this hour are offered", () => {
  const wednesday = new Date(2026, 11, 30, 10, 20);
  assert.deepEqual(names(wednesday), ["In an hour", "This evening", "Tomorrow morning", "Next Monday"]);
  assert.deepEqual(names(new Date(2026, 11, 30, 21)), ["In an hour", "Tomorrow morning", "Next Monday"]);
  // On a Sunday, tomorrow is Monday already.
  assert.deepEqual(names(new Date(2026, 11, 27, 21)), ["In an hour", "Tomorrow morning"]);
  const [, , morning, monday] = wakeTimes(wednesday);
  assert.equal(morning.at.getTime(), new Date(2026, 11, 31, 9).getTime());
  assert.equal(monday.at.getTime(), new Date(2027, 0, 4, 9).getTime());
  assert.equal(wakeTimes(new Date(2026, 11, 30, 1)).find((w) => w.label === "Tomorrow morning").at.getDate(), 30);
});

test("the time is said the way one says it", () => {
  const now = new Date(2026, 11, 30, 23, 30);
  const at = (d) => wakeWords(d.getTime() / 1000, now);
  assert.match(at(new Date(2026, 11, 31, 9)), /^tomorrow, /);
  assert.match(at(new Date(2027, 0, 4, 9)), /^Monday, /);
  assert.doesNotMatch(at(new Date(2026, 11, 30, 23, 50)), /tomorrow|,/);
});

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

const here = dirname(fileURLToPath(import.meta.url));
const server = await createServer({ root: resolve(here, "../../.."), server: { middlewareMode: true }, appType: "custom", logLevel: "error" });
after(() => server.close());
const { SOFT, QUICK, LIVELY, curve, project, rubber, springAt, Speed } = await server.ssrLoadModule("/src/next/motion/spring.ts");

test("a soft spring never passes its place, a lively one does once, and both keep the speed they were given", () => {
  const way = (feel) => Array.from({ length: 200 }, (_, i) => springAt(i / 100, 1, 0, feel)[0]);
  assert.ok(way(SOFT).every((x) => x > -1e-9));
  const low = Math.min(...way(LIVELY));
  assert.ok(low < -0.01 && low > -0.08, String(low));
  for (const feel of [SOFT, QUICK, LIVELY]) {
    const [x, v] = springAt(0, 40, -900, feel);
    assert.deepEqual([Math.round(x), Math.round(v)], [40, -900]);
    // The speed it reports is the way it really goes.
    const [a] = springAt(0.1, 40, -900, feel);
    const [b, vb] = springAt(0.1001, 40, -900, feel);
    assert.ok(Math.abs((b - a) / 0.0001 - vb) < 60);
  }
});

test("the curves written in the two stylesheets are the springs the scripts use", () => {
  for (const sheet of ["motion.css", "../../../cloud/style.css"]) {
    const css = readFileSync(resolve(here, sheet), "utf8");
    for (const [name, feel] of [["--spring", LIVELY], ["--glide", SOFT]]) {
      const written = css.match(new RegExp(`${name}: linear\\(([^)]*)\\)`))[1].split(",").map(Number);
      const real = curve(feel).easing.slice(7, -1).split(",").map(Number);
      assert.equal(written.length, real.length);
      written.forEach((x, i) => assert.ok(Math.abs(x - real[i]) < 0.002, `${sheet} ${name} ${i}`));
    }
  }
});

test("a throw goes further than the hand, an edge gives way less and less, and a hand that rested did not throw", () => {
  assert.equal(Math.round(project(1000)), 499);
  assert.ok(rubber(50, 100) < 50 && rubber(100, 100) - rubber(50, 100) < rubber(50, 100));
  const speed = new Speed();
  for (let t = 0; t <= 80; t += 16) speed.add(t * 2, t);
  assert.equal(Math.round(speed.now(82)), 2000);
  assert.equal(speed.now(200), 0);
});

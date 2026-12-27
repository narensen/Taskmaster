import { test as base, expect, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import type { Plan } from "../src/api";
import { STATE } from "./setup";

/** Nothing is chosen for a person, so a test chooses a provider for every role. */
export const CHOSEN = { master: "grok", mid: "grok", worker: "grok", reviewer: "grok", verifier: "grok" };

export interface Daemon {
  url: string;
  token: string;
  project: string;
  /** The scripted daemon (examples/ui_fixture.rs), when it was built. */
  fixture: { url: string; token: string } | null;
}

/** The suite shares a checkout. Give each review a distinct page so earlier
 * merges of the default shop cannot turn it into an empty diff. */
export function planForPage(id: string): Plan {
  return {
    contracts: [],
    pages: [{ id, route: `/${id}`, owned_glob: `app/${id}/**`, cites: [], brief: `Build ${id}.` }],
    estimate: { tokens: 0, usd: 0 },
  };
}

type RunSnap = { phase?: string; active?: boolean; last_at?: string | number | null; state?: string };

/** Start a run on the scripted daemon and wait until it has finished.
 * A 409 can mean the run is already going, or that the request was saved and then
 * refused because another run still holds the working tree. Only a run that is
 * actually moving should be polled. A saved run that never started is removed
 * and the start is tried again. */
export async function finishedRun(fixture: { url: string; token: string }, id: string, input: string | Plan): Promise<void> {
  const headers = { "content-type": "application/json", authorization: `Bearer ${fixture.token}` };
  const request = typeof input === "string" ? { prompt: input } : { plan: input };
  const body = JSON.stringify({ id, ...request, yes: true, roles: CHOSEN });
  const snap = async (): Promise<RunSnap | null> => {
    const looked = await fetch(`${fixture.url}/api/runs/${id}`, { headers });
    if (!looked.ok) return null;
    return (await looked.json()) as RunSnap;
  };
  const pause = (ms: number) => new Promise((r) => setTimeout(r, ms));

  let started = false;
  let lastStatus = 0;
  for (let attempt = 0; attempt < 8 && !started; attempt++) {
    const made = await fetch(`${fixture.url}/api/runs`, { method: "POST", headers, body });
    lastStatus = made.status;
    if (made.status === 202) {
      started = true;
      break;
    }
    if (made.status !== 409) throw new Error(`run not started: ${made.status} ${await made.text()}`);
    const run = await snap();
    if (run && (run.active || run.phase === "done" || run.phase === "failed")) {
      started = true;
      break;
    }
    await fetch(`${fixture.url}/api/runs/${id}`, { method: "DELETE", headers });
    await pause(250 * (attempt + 1));
  }
  if (!started) throw new Error(`run not started: ${lastStatus}`);

  let lastPhase = "unknown";
  let lastActive = false;
  const deadline = Date.now() + 60_000;
  while (Date.now() < deadline) {
    const run = await snap();
    lastPhase = run?.phase ?? "unknown";
    lastActive = Boolean(run?.active);
    if (run && !run.active && (run.phase === "done" || run.phase === "failed")) return;
    await pause(100);
  }
  throw new Error(`run ${id} did not finish (phase ${lastPhase}, active ${lastActive})`);
}

export const test = base.extend<{ daemon: Daemon; open: (path: string) => Promise<Page>; openFixture: (path: string) => Promise<Page> }>({
  // Playwright requires destructuring even for a fixture with no dependencies.
  // oxlint-disable-next-line no-empty-pattern
  daemon: async ({}, use) => {
    await use(JSON.parse(readFileSync(STATE, "utf8")) as Daemon);
  },
  open: async ({ page, daemon }, use) => {
    await page.addInitScript((token) => {
      if (window.self === window.top) localStorage.setItem("taskmaster.token", token);
    }, daemon.token);
    await use(async (path: string) => {
      await page.goto(daemon.url + path);
      return page;
    });
  },
  openFixture: async ({ page, daemon }, use) => {
    await use(async (path: string) => {
      if (!daemon.fixture) throw new Error("build the scripted daemon: cargo build -p tm-daemon --example ui_fixture");
      await page.addInitScript((token) => {
        if (window.self === window.top) localStorage.setItem("taskmaster.token", token);
      }, daemon.fixture.token);
      await page.goto(daemon.fixture.url + path);
      return page;
    });
  },
});

export { expect };

/** WCAG contrast of each text style on the page against the background it sits on. */
export async function lowContrast(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const lum = (rgb: number[]) => {
      const [r, g, b] = rgb.map((v) => {
        const c = v / 255;
        return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
    };
    // A mixed colour is reported as `color(srgb 0.9 0.8 0.7)`, from 0 to 1.
    const parse = (s: string) => {
      const n = (s.match(/[\d.]+(?:e-?\d+)?/g) ?? []).map(Number);
      return s.startsWith("color(srgb") ? n.map((v, i) => (i < 3 ? v * 255 : v)) : n;
    };
    const bgOf = (el: Element | null): number[] => {
      while (el) {
        const c = parse(getComputedStyle(el).backgroundColor);
        if (c.length >= 3 && (c.length < 4 || c[3]! > 0.5)) return c.slice(0, 3);
        el = el.parentElement;
      }
      return parse(getComputedStyle(document.body).backgroundColor).slice(0, 3);
    };
    const bad: string[] = [];
    for (const el of Array.from(document.querySelectorAll("h1, h2, h3, p, li, a, span, th, td, dt, dd, summary, button, code, figcaption"))) {
      if (!el.textContent?.trim() || (el as HTMLElement).offsetParent === null) continue;
      const fg = parse(getComputedStyle(el).color);
      const bg = bgOf(el);
      const [a, b] = [lum(fg), lum(bg)].sort((x, y) => y - x);
      const ratio = (a! + 0.05) / (b! + 0.05);
      if (ratio < 4.5) bad.push(`${el.tagName.toLowerCase()}.${(el as HTMLElement).className} "${el.textContent.trim().slice(0, 30)}" ${ratio.toFixed(2)}`);
    }
    return bad;
  });
}


/** A server-sent event body that sends `events` and ends. */
export function sse(events: { event: string; data: unknown }[]): string {
  return events.map((e) => `event: ${e.event}\ndata: ${JSON.stringify(e.data)}\n\n`).join("");
}

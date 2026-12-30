import AsyncStorage from "@react-native-async-storage/async-storage";
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { Alert, AppState } from "react-native";
import { getLocalVoiceNative } from "../modules/taskmaster-local-voice";
import type { TaskmasterClient } from "./transport/client";
import { appFile, savedPage, startPage, wantsApp, wantsPage, type Page, type Trial, type UpdateState } from "./updateLogic";

/**
 * The app keeps itself up to date from the person's own computer. New screens come as one signed page and show
 * the next time the app is opened. A new app is fetched over whatever network the phone has and put in place while nobody looks, or with one tap
 * where Android wants to ask.
 */
let insideCache: Page | null = null;
function getInside(): Page {
  return (insideCache ??= require("../phone-shell.json") as Page);
}
const { level }: { level: number } = require("../shell-level.json");
const TRIAL = "taskmaster.page.trial";
const REFUSED = "taskmaster.app.refused";
const LOOK_EVERY_MS = 20 * 60_000;
/** Back after this long is as good as opening the app again. */
const AWAY_MS = 20 * 60_000;

const native = getLocalVoiceNative();
let page: Page | null = null;
let next: Page | null = null;
let trial: Trial | null = null;
const listeners = new Set<() => void>();

async function show(found: Page): Promise<void> {
  const step = startPage(trial, found.made);
  if (step === "bad") {
    await native?.dropPage?.();
    return;
  }
  // Written down before the page starts: if it takes the app with it, the next start knows.
  trial = step;
  await AsyncStorage.setItem(TRIAL, JSON.stringify(step));
  page = found;
  for (const l of listeners) l();
}

/** Before the first page is shown. Never fails and never waits for a network. */
export async function openPage(): Promise<void> {
  const inside = getInside();
  page ??= inside;
  try {
    const [raw, kept] = await Promise.all([native?.readPage?.() ?? null, AsyncStorage.getItem(TRIAL)]);
    trial = kept ? (JSON.parse(kept) as Trial) : null;
    const found = savedPage(raw, inside, level);
    if (found) await show(found);
    else if (raw) await native?.dropPage?.();
  } catch {
    page = inside;
  }
}

export function usePage(): Page {
  return useSyncExternalStore((cb) => { listeners.add(cb); return () => listeners.delete(cb); }, () => (page ??= getInside()));
}

/** The page came up and asked for the bots. */
export function pageWorks(): void {
  const current = page ?? getInside();
  if (current === insideCache || trial?.good === current.made) return;
  trial = { made: current.made, tries: 0, good: current.made };
  void AsyncStorage.setItem(TRIAL, JSON.stringify(trial)).catch(() => {});
}

let awaySince = 0;
AppState.addEventListener("change", (state) => {
  if (state === "background") awaySince = Date.now();
  if (state !== "active" || !next || !awaySince || Date.now() - awaySince < AWAY_MS) return;
  const found = next;
  next = null;
  void show(found).catch(() => {});
});

const looked = new Map<string, number>();
let looking = false;

let now: Omit<UpdateState, "version"> = { phase: "idle" };
/** Set while the app shows a computer. */
let hands: { look(): Promise<void>; install(): void } | null = null;

export async function updateState(): Promise<UpdateState | null> {
  if (!native?.appBuild) return null;
  const [build, waits] = await Promise.all([native.appBuild(), native.waitingApp?.() ?? null]);
  if (waits && now.phase !== "installing" && now.phase !== "fetching") now = { phase: "ready", next: waits };
  const got = now.phase === "fetching" ? await native.fetchedApp?.() : undefined;
  return { version: build.version, ...now, got };
}

/** Asked by hand, so it does not wait its turn, and tells what went wrong. */
export async function checkUpdate(): Promise<UpdateState | null> {
  if (!looking) void hands?.look();
  return updateState();
}

export async function installUpdate(): Promise<UpdateState | null> {
  hands?.install();
  return updateState();
}

/** One small question per computer every 20 minutes while the app is in front, and again soon when a try broke off. Fetches only what is newer. */
async function look(client: TaskmasterClient, byHand = false): Promise<string | null> {
  if (!native?.appBuild || looking) return null;
  const id = client.profile.id;
  if (!byHand && Date.now() - (looked.get(id) ?? 0) < LOOK_EVERY_MS) return null;
  looking = true;
  now = { phase: "checking" };
  try {
    const offer = await client.appOffer();
    if (!offer) throw new Error("Updates come straight from your computer, and this phone only reaches it through the cloud. Pair it again with the code on the computer.");
    const build = await native.appBuild();
    const newer = (offer.app?.code ?? 0) > build.code;
    let whole = true;
    const currentPage = page ?? getInside();
    if (wantsPage(offer.page, Math.max(currentPage.made, next?.made ?? 0), level, trial)) {
      // New screens that do not arrive must not keep a new app away.
      try {
        next = savedPage(await native.fetchPage!(offer.base, offer.token, offer.page.sign), getInside(), level);
      } catch {
        whole = false;
      }
    }
    if (!wantsApp(offer.app, build.code, (await AsyncStorage.getItem(REFUSED)) ?? "")) {
      if (whole) looked.set(id, Date.now());
      now = !offer.app ? { phase: "failed", problem: "This computer has no phone app to offer." } : newer ? { phase: "failed", problem: "The version on your computer was signed with another key, so it can’t replace this app." } : { phase: "latest" };
      return null;
    }
    now = { phase: "fetching", next: offer.app.version, size: offer.app.size };
    try {
      const version = await native.fetchApp!(offer.base, offer.token, offer.app.size);
      looked.set(id, Date.now());
      now = { phase: "ready", next: version };
      return version;
    } catch (err) {
      if (String(err).includes("maker of this app")) await AsyncStorage.setItem(REFUSED, appFile(offer.app));
      throw err;
    }
  } catch (err) {
    // An older computer has nothing to offer, and a lost road is tried again later.
    now = { phase: "failed", problem: plain(err) };
    return null;
  } finally {
    looking = false;
  }
}

/** Android wraps the reason in the names of its own classes. */
function plain(err: unknown): string {
  const text = String(err instanceof Error ? err.message : err).split(/Caused by:|Exception:/).pop()!.trim();
  return /network|connect|timed? ?out|socket|stream|unreachable/i.test(text) || !text ? "The download broke off. Check that your computer is on." : text;
}

/** The version that waits for a tap. `busy` keeps a talk from being cut off by a quiet install. */
export function useUpdates(client: TaskmasterClient, busy: boolean) {
  const [version, setVersion] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  const latest = useRef({ busy, version });
  latest.current = { busy, version };
  useEffect(() => {
    void native?.waitingApp?.().then((v) => v && setVersion(v)).catch(() => {});
    const sub = native?.installApp ? native.addListener("onInstall", ({ problem }) => {
      setWorking(false);
      now = problem ? { phase: "failed", problem } : { phase: "idle" };
      if (problem) Alert.alert("Couldn’t update Taskmaster", problem);
    }) : undefined;
    return () => sub?.remove();
  }, []);
  useEffect(() => {
    const ask = () => {
      if (AppState.currentState === "active") void look(client).then((v) => v && setVersion(v));
    };
    // The road is found a moment after the app opens.
    const first = setTimeout(ask, 6000);
    const timer = setInterval(ask, 5 * 60_000);
    const sub = AppState.addEventListener("change", (state) => {
      if (state === "active") return ask();
      if (state === "background" && latest.current.version && !latest.current.busy) void native?.installApp?.(true).catch(() => {});
    });
    return () => {
      clearTimeout(first);
      clearInterval(timer);
      sub.remove();
    };
  }, [client]);
  const install = useCallback(() => {
    setWorking(true);
    now = { phase: "installing", next: latest.current.version ?? undefined };
    void native?.installApp?.(false).then((started) => {
      if (started) return;
      setWorking(false);
      now = { phase: "idle" };
    }).catch((err: unknown) => {
      setWorking(false);
      now = { phase: "failed", problem: plain(err) };
      Alert.alert("Couldn’t update Taskmaster", err instanceof Error ? err.message : "Try again.");
    });
  }, []);
  useEffect(() => {
    hands = { look: async () => { const v = await look(client, true); if (v) setVersion(v); }, install };
    return () => { hands = null; };
  }, [client, install]);
  return { version, working, install, later: useCallback(() => setVersion(null), []) };
}

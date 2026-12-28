import AsyncStorage from "@react-native-async-storage/async-storage";
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { Alert, AppState } from "react-native";
import { getLocalVoiceNative } from "../modules/taskmaster-local-voice";
import type { TaskmasterClient } from "./transport/client";
import { appFile, savedPage, startPage, wantsApp, wantsPage, type Page, type Trial } from "./updateLogic";

/**
 * The app keeps itself up to date from the person's own computer. New screens come as one signed page and show
 * the next time the app is opened. A new app is fetched over whatever network the phone has and put in place while nobody looks, or with one tap
 * where Android wants to ask.
 */
const inside: Page = require("../phone-shell.json");
const { level }: { level: number } = require("../shell-level.json");
const TRIAL = "taskmaster.page.trial";
const REFUSED = "taskmaster.app.refused";
const LOOK_EVERY_MS = 20 * 60_000;
/** Back after this long is as good as opening the app again. */
const AWAY_MS = 20 * 60_000;

const native = getLocalVoiceNative();
let page = inside;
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
  return useSyncExternalStore((cb) => { listeners.add(cb); return () => listeners.delete(cb); }, () => page);
}

/** The page came up and asked for the bots. */
export function pageWorks(): void {
  if (page === inside || trial?.good === page.made) return;
  trial = { made: page.made, tries: 0, good: page.made };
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

/** One small question per computer every 20 minutes while the app is in front, and again soon when a try broke off. Fetches only what is newer. */
async function look(client: TaskmasterClient): Promise<string | null> {
  if (!native?.appBuild || looking) return null;
  const id = client.profile.id;
  if (Date.now() - (looked.get(id) ?? 0) < LOOK_EVERY_MS) return null;
  looking = true;
  try {
    const offer = await client.appOffer();
    if (!offer) return null;
    const build = await native.appBuild();
    let whole = true;
    if (wantsPage(offer.page, Math.max(page.made, next?.made ?? 0), level, trial)) {
      // New screens that do not arrive must not keep a new app away.
      try {
        next = savedPage(await native.fetchPage!(offer.base, offer.token, offer.page.sign), inside, level);
      } catch {
        whole = false;
      }
    }
    if (!wantsApp(offer.app, build.code, (await AsyncStorage.getItem(REFUSED)) ?? "")) {
      if (whole) looked.set(id, Date.now());
      return null;
    }
    try {
      const version = await native.fetchApp!(offer.base, offer.token, offer.app.size);
      looked.set(id, Date.now());
      return version;
    } catch (err) {
      if (String(err).includes("maker of this app")) await AsyncStorage.setItem(REFUSED, appFile(offer.app));
      throw err;
    }
  } catch {
    // An older computer has nothing to offer, and a lost road is tried again later.
    return null;
  } finally {
    looking = false;
  }
}

/** The version that waits for a tap. `busy` keeps a talk from being cut off by a quiet install. */
export function useUpdates(client: TaskmasterClient, busy: boolean) {
  const [version, setVersion] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  const now = useRef({ busy, version });
  now.current = { busy, version };
  useEffect(() => {
    void native?.waitingApp?.().then((v) => v && setVersion(v)).catch(() => {});
    const sub = native?.installApp ? native.addListener("onInstall", ({ problem }) => {
      setWorking(false);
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
      if (state === "background" && now.current.version && !now.current.busy) void native?.installApp?.(true).catch(() => {});
    });
    return () => {
      clearTimeout(first);
      clearInterval(timer);
      sub.remove();
    };
  }, [client]);
  const install = useCallback(() => {
    setWorking(true);
    void native?.installApp?.(false).then((started) => started || setWorking(false)).catch((err: unknown) => {
      setWorking(false);
      Alert.alert("Couldn’t update Taskmaster", err instanceof Error ? err.message : "Try again.");
    });
  }, []);
  return { version, working, install, later: useCallback(() => setVersion(null), []) };
}

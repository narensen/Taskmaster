import AsyncStorage from "@react-native-async-storage/async-storage";
import * as Notifications from "expo-notifications";
import { useEffect } from "react";
import { AppState, Linking, PermissionsAndroid } from "react-native";
import { getLocalVoiceNative } from "../modules/taskmaster-local-voice";
import type { MachineProfile } from "./types";
import { askNow, followed, setupSteps, wishOf, type NoticeState, type Settled, type SetupStep, type Wish } from "./noticeLogic";

/**
 * Notifications about the bots, straight from the person's own computers. The phone's own service holds a line to
 * each computer that has work going on, so nothing passes a push service. This file only says whom to follow.
 */
const KEY = "taskmaster.notices";
const SETTLED = "taskmaster.setup";
const native = getLocalVoiceNative();
let machines: MachineProfile[] = [];
let wish: Wish | undefined;
let told = "";

async function read(): Promise<Wish> {
  const raw = await AsyncStorage.getItem(KEY).catch(() => null);
  try {
    if (raw) return wishOf(JSON.parse(raw) as Partial<Wish>);
  } catch { /* written by something else */ }
  return wishOf({});
}

async function apply(): Promise<void> {
  if (!native?.followNotes || !wish) return;
  const { granted } = await Notifications.getPermissionsAsync();
  const hosts = wish.on && granted ? followed(machines) : [];
  const next = hosts.length ? JSON.stringify({ said: wish.said, calls: wish.calls, hosts }) : "";
  if (next === told) return;
  await native.followNotes(next || null);
  told = next;
}

export async function noticeState(): Promise<NoticeState | null> {
  if (!native?.notesState) return null;
  wish ??= await read();
  await apply().catch(() => {});
  const settled = await settledBefore();
  const mic = await PermissionsAndroid.check(PermissionsAndroid.PERMISSIONS.RECORD_AUDIO).catch(() => undefined);
  const now = { ...wish, ...(await native.notesState()), mic, reach: followed(machines).length > 0 };
  const setup = setupSteps(now, settled);
  return { ...now, setup, ask: askNow(setup, settled, Date.now()) };
}

async function settledBefore(): Promise<Settled> {
  try {
    return (JSON.parse((await AsyncStorage.getItem(SETTLED)) ?? "{}") ?? {}) as Settled;
  } catch {
    return {};
  }
}

/** Opens one of Android's own pages and waits until the person is back from it. */
async function there(open: () => Promise<unknown>): Promise<void> {
  let left = false;
  let back = () => {};
  const returned = new Promise<void>((done) => { back = done; });
  const sub = AppState.addEventListener("change", (state) => {
    if (state !== "active") left = true;
    else if (left) back();
  });
  // Some pages never open, and some people stay. Neither may hold up the rest.
  const never = setTimeout(() => { if (!left) back(); }, 2500);
  const long = setTimeout(back, 60_000);
  try {
    if ((await open()) === false) return;
    await returned;
  } finally {
    sub.remove();
    clearTimeout(never);
    clearTimeout(long);
  }
}

/** One step of the setup, or how it ended: "done", "later". Gives what is missing after it. */
export async function setUp(step: unknown): Promise<NoticeState | null> {
  if (step === "done" || step === "later") {
    const settled = { ...(await settledBefore()), ...(step === "done" ? { done: true, later: Date.now() } : { later: Date.now() }) };
    await AsyncStorage.setItem(SETTLED, JSON.stringify(settled));
    return noticeState();
  }
  const steps: Record<SetupStep, () => Promise<unknown>> = {
    notify: async () => {
      const { granted, canAskAgain } = await Notifications.requestPermissionsAsync();
      if (!granted && !canAskAgain) await there(async () => native?.notesSettings?.());
      return changeNotices({ on: true }).catch(() => {});
    },
    mic: async () => {
      const got = await PermissionsAndroid.request(PermissionsAndroid.PERMISSIONS.RECORD_AUDIO);
      if (got === "never_ask_again") await there(() => Linking.openSettings());
    },
    calls: () => changeNotices({ calls: true }).catch(() => {}),
    screen: () => there(async () => native?.askFullScreen?.()),
    battery: () => there(async () => (await native?.askBackground?.("limits")) || native?.askBattery?.()),
    data: () => there(async () => native?.askBackground?.("data")),
    maker: async () => {
      await AsyncStorage.setItem(SETTLED, JSON.stringify({ ...(await settledBefore()), maker: true }));
      await there(async () => native?.askBackground?.("maker"));
    },
  };
  if (typeof step === "string" && Object.hasOwn(steps, step)) await steps[step as SetupStep]();
  return noticeState();
}

/** Opens Talk as a call the person starts. False when this phone or this computer has only the older way. */
export async function startTalk(machine: MachineProfile, bot: string, name: string): Promise<boolean> {
  const [host] = followed([machine]);
  if (!native?.startTalk || !host || (machine.tier !== "direct" && !host.road)) return false;
  await native.startTalk(JSON.stringify(host), bot, name);
  return true;
}

export async function changeNotices(next: unknown): Promise<NoticeState | null> {
  const change = (next ?? {}) as Partial<Wish>;
  if (change.on) {
    const { granted, canAskAgain } = await Notifications.requestPermissionsAsync();
    if (!granted) {
      if (!canAskAgain) await native?.notesSettings?.();
      throw new Error("Allow notifications for Taskmaster in your phone’s settings.");
    }
  }
  if (change.calls) {
    const mic = await PermissionsAndroid.request(PermissionsAndroid.PERMISSIONS.RECORD_AUDIO);
    if (mic !== "granted") throw new Error("A call needs the microphone. Allow it for Taskmaster in your phone’s settings.");
  }
  const before = wish ?? (await read());
  wish = wishOf({ on: change.on ?? before.on, said: change.said ?? before.said, calls: change.calls ?? before.calls });
  await AsyncStorage.setItem(KEY, JSON.stringify(wish));
  await apply();
  return noticeState();
}

export async function askBattery(): Promise<void> {
  await native?.askBattery?.();
}

/** Opens Android's page where a call may fill the locked screen. */
export async function askFullScreen(): Promise<void> {
  await native?.askFullScreen?.();
}

/** Rings this phone now, so the person can see and hear how it is. */
export async function tryCall(what: unknown): Promise<void> {
  const { host, bot, name } = (what ?? {}) as Record<string, unknown>;
  if (!native?.tryCall) throw new Error("Update the Taskmaster app first.");
  await native.tryCall(String(host ?? ""), String(bot ?? ""), String(name ?? "Taskmaster"));
}

/** The bots' faces, for notifications and calls while the app is closed. */
export async function keepFaces(faces: unknown): Promise<void> {
  if (!Array.isArray(faces)) return;
  for (const { bot, colour, picture } of faces.slice(0, 60) as Record<string, unknown>[]) {
    if (typeof bot === "string" && typeof colour === "string" && typeof picture === "string") await native?.keepFace?.(bot, colour, picture);
  }
}

/** Keeps the phone's service in step with the paired computers. The page asks for what is missing. */
export function useNotices(list: MachineProfile[]): void {
  useEffect(() => {
    machines = list;
    if (!native?.followNotes) return;
    void (async () => {
      wish ??= await read();
      await apply();
    })().catch(() => {});
  }, [list]);
}

import AsyncStorage from "@react-native-async-storage/async-storage";
import * as Notifications from "expo-notifications";
import { useEffect } from "react";
import { PermissionsAndroid } from "react-native";
import { getLocalVoiceNative } from "../modules/taskmaster-local-voice";
import type { MachineProfile } from "./types";
import { followed, wishOf, type NoticeState, type Wish } from "./noticeLogic";

/**
 * Notifications about the bots, straight from the person's own computers. The phone's own service holds a line to
 * each computer that has work going on, so nothing passes a push service. This file only says whom to follow.
 */
const KEY = "taskmaster.notices";
const native = getLocalVoiceNative();
let machines: MachineProfile[] = [];
let wish: Wish | undefined;
let told = "";

async function read(): Promise<Wish & { asked: boolean }> {
  const raw = await AsyncStorage.getItem(KEY).catch(() => null);
  try {
    if (raw) return { ...wishOf(JSON.parse(raw) as Partial<Wish>), asked: true };
  } catch { /* written by something else */ }
  return { ...wishOf({}), asked: false };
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
  return { ...wish, ...(await native.notesState()), reach: followed(machines).length > 0 };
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

/** Keeps the phone's service in step with the paired computers. Asks for permission once, a moment after the first start. */
export function useNotices(list: MachineProfile[]): void {
  useEffect(() => {
    machines = list;
    if (!native?.followNotes) return;
    let alive = true;
    void (async () => {
      const kept = await read();
      wish ??= wishOf(kept);
      await apply();
      if (kept.asked || !followed(list).length) return;
      await new Promise((done) => setTimeout(done, 3000));
      if (!alive) return;
      await Notifications.requestPermissionsAsync();
      await AsyncStorage.setItem(KEY, JSON.stringify(wish));
      await apply();
    })().catch(() => {});
    return () => { alive = false; };
  }, [list]);
}

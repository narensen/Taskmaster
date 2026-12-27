import AsyncStorage from "@react-native-async-storage/async-storage";
import * as Notifications from "expo-notifications";
import { useEffect } from "react";
import { getLocalVoiceNative } from "../modules/taskmaster-local-voice";
import type { MachineProfile } from "./types";
import { followed } from "./noticeLogic";

/**
 * Notifications about the bots, straight from the person's own computers. The phone's own service holds a line to
 * each computer that has work going on, so nothing passes a push service. This file only says whom to follow.
 */
const KEY = "taskmaster.notices";
interface Wish { on: boolean; said: boolean }
export interface NoticeState extends Wish {
  /** Android lets this app show notifications. */
  allowed: boolean;
  /** Android lets it run while the phone sleeps. */
  battery: boolean;
  /** At least one computer can be asked without the cloud. */
  reach: boolean;
}

const native = getLocalVoiceNative();
let machines: MachineProfile[] = [];
let wish: Wish | undefined;
let told = "";

async function read(): Promise<Wish & { asked: boolean }> {
  const raw = await AsyncStorage.getItem(KEY).catch(() => null);
  try {
    if (raw) return { on: true, said: true, ...(JSON.parse(raw) as Partial<Wish>), asked: true };
  } catch { /* written by something else */ }
  return { on: true, said: true, asked: false };
}

async function apply(): Promise<void> {
  if (!native?.followNotes || !wish) return;
  const { granted } = await Notifications.getPermissionsAsync();
  const hosts = wish.on && granted ? followed(machines) : [];
  const next = hosts.length ? JSON.stringify({ said: wish.said, hosts }) : "";
  if (next === told) return;
  await native.followNotes(next || null);
  told = next;
}

export async function noticeState(): Promise<NoticeState | null> {
  if (!native?.notesState) return null;
  wish ??= await read();
  await apply().catch(() => {});
  return { on: wish.on, said: wish.said, ...(await native.notesState()), reach: followed(machines).length > 0 };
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
  const before = wish ?? (await read());
  wish = { on: change.on ?? before.on, said: change.said ?? before.said };
  await AsyncStorage.setItem(KEY, JSON.stringify(wish));
  await apply();
  return noticeState();
}

export async function askBattery(): Promise<void> {
  await native?.askBattery?.();
}

/** Keeps the phone's service in step with the paired computers. Asks for permission once, a moment after the first start. */
export function useNotices(list: MachineProfile[]): void {
  useEffect(() => {
    machines = list;
    if (!native?.followNotes) return;
    let alive = true;
    void (async () => {
      const kept = await read();
      wish ??= { on: kept.on, said: kept.said };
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

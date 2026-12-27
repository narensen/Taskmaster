import AsyncStorage from "@react-native-async-storage/async-storage";
import type { MachineProfile } from "../types";
import { joinRoutes } from "./machineLogic";

export {
  claimPhonePairing,
  detectLidCloseFailover,
  ensureSupabaseSession,
  isTailscaleHost,
  learnRoad,
  normalizeBaseUrl,
  parsePairingUri,
  probeMachineTier,
  redactPairingInput,
  refreshSupabaseSession,
  signInSupabasePhone,
  type LidCloseFailover,
  type ParsedPairingPayload,
  type ProbeResult,
  type SupabasePhoneSession,
} from "./machineLogic";

const STORAGE_KEY = "taskmaster.mobile.machines.v1";
const ACTIVE_KEY = "taskmaster.mobile.active_machine.v1";

const memoryFallback = new Map<string, string>();

async function storageGet(key: string): Promise<string | null> {
  try {
    return await AsyncStorage.getItem(key);
  } catch {
    return memoryFallback.get(key) ?? null;
  }
}

async function storageSet(key: string, value: string): Promise<void> {
  memoryFallback.set(key, value);
  try {
    await AsyncStorage.setItem(key, value);
  } catch {
    // Keep in-memory fallback on web/test environments without native storage.
  }
}

export async function loadMachines(): Promise<{
  machines: MachineProfile[];
  activeId: string | null;
}> {
  const [rawList, activeId] = await Promise.all([
    storageGet(STORAGE_KEY),
    storageGet(ACTIVE_KEY),
  ]);
  let machines: MachineProfile[] = [];
  if (rawList) {
    try {
      const parsed = JSON.parse(rawList);
      if (Array.isArray(parsed)) {
        machines = parsed as MachineProfile[];
      }
    } catch {
      machines = [];
    }
  }
  const joined = joinRoutes(machines);
  const known = joined.some((m) => m.id === activeId);
  return { machines: joined, activeId: known ? activeId : activeId?.replace(/-direct$/, "") ?? null };
}

export async function saveMachines(
  machines: MachineProfile[],
  activeId: string | null
): Promise<void> {
  await Promise.all([
    storageSet(STORAGE_KEY, JSON.stringify(machines)),
    storageSet(ACTIVE_KEY, activeId ?? ""),
  ]);
}

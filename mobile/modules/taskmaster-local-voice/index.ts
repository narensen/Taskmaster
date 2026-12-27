import { requireOptionalNativeModule } from "expo-modules-core";

export interface LocalVoiceNativeStatus {
  nativeModule: boolean;
  sherpaLinked: boolean;
  sttReady: boolean;
  vadReady: boolean;
  ttsReady: boolean;
  modelsDir: string;
}

/** Why the app was opened: something was shared to it, or a shortcut to a bot was pressed. */
export type Launch =
  | { kind: "share"; text: string; files: { name: string; data: string }[]; skipped: number }
  | { kind: "open"; bot: string; talk: boolean };

export interface TaskmasterLocalVoiceInterface {
  /** Opens the door to a computer and gives its port on this phone. */
  openRoad?(id: string, relay: string | null, near: string[]): Promise<number>;
  /** How that computer is reached now: straight, or through a relay. Nothing while it is not connected. */
  roadState?(id: string): Promise<{ straight: boolean; ms: number } | null>;
  takeLaunch?(): Promise<Launch | null>;
  setShortcuts?(bots: { id: string; name: string }[]): Promise<void>;
  addListener(event: "onLaunch", fn: () => void): { remove(): void };
  startLive(): Promise<void>;
  cloudOffer(): Promise<string>;
  startCloud(url: string, topic: string, peer: string): Promise<void>;
  startDuplex(url: string, authorization: string): Promise<void>;
  endLive(): Promise<void>;
  sayLive(text: string): Promise<void>;
  interruptLive(): Promise<void>;
  addListener(event: "onLiveVoice", fn: (event: { kind: string; text: string }) => void): { remove(): void };
  openClock(hour: number, minute: number, seconds: number, label: string): Promise<void>;
  nextAlarm(): Promise<number | null>;
  agenda(): Promise<{ title: string; at: number; allDay: boolean }[]>;
  getStatus: () => Promise<LocalVoiceNativeStatus>;
  downloadModelFile: (url: string, relPath: string) => Promise<{ ok: boolean; path: string; bytes: number }>;
  stopSpeaking: () => boolean;
  playPcmFloat: (samples: number[], sampleRate: number) => Promise<{ interrupted: boolean }>;
  startVadMonitor: (silenceEndpointMs: number) => boolean;
  stopVadMonitor: () => boolean;
}

export function getLocalVoiceNative(): TaskmasterLocalVoiceInterface | null {
  try {
    return requireOptionalNativeModule<TaskmasterLocalVoiceInterface>("TaskmasterLocalVoice");
  } catch {
    return null;
  }
}

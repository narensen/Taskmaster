import { requireOptionalNativeModule } from "expo-modules-core";

export interface LocalVoiceNativeStatus {
  nativeModule: boolean;
  sherpaLinked: boolean;
  sttReady: boolean;
  vadReady: boolean;
  ttsReady: boolean;
  modelsDir: string;
}

export interface TaskmasterLocalVoiceInterface {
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

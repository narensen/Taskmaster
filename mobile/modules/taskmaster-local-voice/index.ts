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

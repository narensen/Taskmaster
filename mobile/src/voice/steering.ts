import { Audio } from "expo-av";
import type { TaskmasterClient } from "../transport/client";
import {
  buildRepoSymbolIndex,
  groundVoiceTranscript,
  type RepoSymbolIndex,
} from "./symbolGrounding";

export { buildRepoSymbolIndex, groundVoiceTranscript, type RepoSymbolIndex };

const BEST = Audio.RecordingOptionsPresets.HIGH_QUALITY!;
/** Speech needs one channel at 16 kHz. A quarter of the usual size, so it leaves the phone sooner. */
const SPEECH: Audio.RecordingOptions = {
  ...BEST,
  isMeteringEnabled: false,
  android: { ...BEST.android, sampleRate: 16000, numberOfChannels: 1, bitRate: 32000 },
  ios: { ...BEST.ios, sampleRate: 16000, numberOfChannels: 1, bitRate: 32000 },
};

export interface ActiveVoiceRecording {
  stopAndTranscribe: (
    client: TaskmasterClient,
    index: RepoSymbolIndex
  ) => Promise<{ text: string; matchedPaths: string[] }>;
  cancel: () => Promise<void>;
}

/**
 * Start a push-to-talk microphone capture via `expo-av`, uploading base64 audio to the
 * daemon's `/api/computer/voice/transcribe` (or Supabase `voice.transcribe`) endpoint.
 */
export async function startPushToTalk(): Promise<ActiveVoiceRecording> {
  const perm = await Audio.requestPermissionsAsync();
  if (!perm.granted) {
    throw new Error("Microphone permission is required for voice steering.");
  }
  await Audio.setAudioModeAsync({
    allowsRecordingIOS: true,
    playsInSilentModeIOS: true,
  });
  const { recording } = await Audio.Recording.createAsync(SPEECH);

  return {
    stopAndTranscribe: async (client, index) => {
      await recording.stopAndUnloadAsync();
      const uri = recording.getURI();
      if (!uri) {
        throw new Error("Audio recording produced no file URI.");
      }
      const res = await fetch(uri);
      const blob = await res.blob();
      const base64 = await blobToBase64(blob);
      const rawText = await client.transcribeAudio(base64, "audio/m4a", "steer.m4a");
      return groundVoiceTranscript(rawText, index);
    },
    cancel: async () => {
      try {
        await recording.stopAndUnloadAsync();
      } catch {
        // Already stopped.
      }
    },
  };
}

function blobToBase64(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(new Error("Failed to encode recorded audio."));
    reader.onloadend = () => {
      const value = typeof reader.result === "string" ? reader.result : "";
      const comma = value.indexOf(",");
      resolve(comma >= 0 ? value.slice(comma + 1) : value);
    };
    reader.readAsDataURL(blob);
  });
}

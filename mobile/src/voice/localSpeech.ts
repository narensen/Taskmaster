import { Audio } from "expo-av";
import type { TaskmasterClient } from "../transport/client";
import { getLocalVoiceNative, type LocalVoiceNativeStatus } from "../../modules/taskmaster-local-voice";

export interface MobileSpeechCapabilities {
  onDeviceStt: boolean;
  onDeviceTts: boolean;
  onDeviceVad: boolean;
  cloudFallback: boolean;
  nativeLinked: boolean;
}

let activePlaybackSound: Audio.Sound | null = null;

export async function probeMobileSpeechCapabilities(): Promise<MobileSpeechCapabilities> {
  const nativeMod = getLocalVoiceNative();
  if (!nativeMod) {
    return {
      onDeviceStt: false,
      onDeviceTts: false,
      onDeviceVad: false,
      cloudFallback: true,
      nativeLinked: false,
    };
  }
  try {
    const st: LocalVoiceNativeStatus = await nativeMod.getStatus();
    return {
      onDeviceStt: st.sttReady,
      onDeviceTts: st.ttsReady,
      onDeviceVad: st.vadReady,
      cloudFallback: !st.sttReady || !st.ttsReady,
      nativeLinked: st.nativeModule && st.sherpaLinked,
    };
  } catch {
    return {
      onDeviceStt: false,
      onDeviceTts: false,
      onDeviceVad: false,
      cloudFallback: true,
      nativeLinked: false,
    };
  }
}

/** Immediately stop phone TTS playback within <150 ms (barge-in). */
export async function stopMobileSpeech(): Promise<void> {
  const nativeMod = getLocalVoiceNative();
  if (nativeMod) {
    try {
      nativeMod.stopSpeaking();
    } catch {
      // Ignore
    }
  }
  if (activePlaybackSound) {
    const s = activePlaybackSound;
    activePlaybackSound = null;
    try {
      await s.stopAsync();
      await s.unloadAsync();
    } catch {
      // Ignore
    }
  }
}

/**
 * Speak text on phone: uses native Kokoro module when linked & ready, or falls back
 * through the daemon/relay `voice.speak` WAV endpoint (`cloudFallback: true` when remote fallback runs).
 */
export async function speakOnMobile(
  client: TaskmasterClient,
  text: string,
  opts?: { voice?: string; botId?: string }
): Promise<{ cloudFallback: boolean }> {
  const clean = text.replace(/\s+/g, " ").trim();
  if (!clean) return { cloudFallback: false };
  await stopMobileSpeech();

  const res = await client.synthesizeSpeech(clean, opts);
  if (!res.wavBase64) {
    return { cloudFallback: res.cloudFallback };
  }
  await Audio.setAudioModeAsync({
    allowsRecordingIOS: false,
    playsInSilentModeIOS: true,
  });
  const uri = `data:audio/wav;base64,${res.wavBase64}`;
  const { sound } = await Audio.Sound.createAsync({ uri }, { shouldPlay: true });
  activePlaybackSound = sound;
  await new Promise<void>((resolve) => {
    sound.setOnPlaybackStatusUpdate((status) => {
      if ("didJustFinish" in status && status.didJustFinish) {
        if (activePlaybackSound === sound) activePlaybackSound = null;
        void sound.unloadAsync().catch(() => {});
        resolve();
      }
    });
  });
  return { cloudFallback: res.cloudFallback };
}

import { Audio } from "expo-av";
import type { TaskmasterClient } from "../transport/client";
import { getLocalVoiceNative, type LocalVoiceNativeStatus } from "../../modules/taskmaster-local-voice";
import { splitSpeechSentences } from "./voiceRouting";

export interface MobileSpeechCapabilities {
  onDeviceStt: boolean;
  onDeviceTts: boolean;
  onDeviceVad: boolean;
  cloudFallback: boolean;
  nativeLinked: boolean;
}

let activePlaybackSound: Awaited<ReturnType<typeof Audio.Sound.createAsync>>["sound"] | null = null;
let activePlaybackResolve: (() => void) | null = null;
let playbackGeneration = 0;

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
  playbackGeneration += 1;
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
  if (activePlaybackResolve) {
    const resolve = activePlaybackResolve;
    activePlaybackResolve = null;
    resolve();
  }
}

/**
 * Speak text on phone: splits long replies into sentences and pipelines the next sentence fetch
 * so first audio plays faster via direct Wi-Fi or Supabase `voice.speak`, stopping cleanly on barge-in.
 */
export async function speakOnMobile(
  client: TaskmasterClient,
  text: string,
  opts?: { voice?: string; botId?: string }
): Promise<{ cloudFallback: boolean }> {
  const sentences = splitSpeechSentences(text);
  if (sentences.length === 0) return { cloudFallback: false };
  await stopMobileSpeech();
  const gen = playbackGeneration;

  await Audio.setAudioModeAsync({
    allowsRecordingIOS: false,
    playsInSilentModeIOS: true,
  });

  let usedCloud = false;
  let pending = client.synthesizeSpeech(sentences[0]!, opts);
  for (let i = 0; i < sentences.length; i++) {
    if (gen !== playbackGeneration) break;
    const res = await pending;
    if (gen !== playbackGeneration) break;
    const nextPending =
      i + 1 < sentences.length ? client.synthesizeSpeech(sentences[i + 1]!, opts) : null;
    if (res.cloudFallback) usedCloud = true;
    if (!res.wavBase64) {
      if (nextPending) pending = nextPending;
      continue;
    }
    const uri = `data:audio/wav;base64,${res.wavBase64}`;
    const { sound } = await Audio.Sound.createAsync({ uri }, { shouldPlay: true });
    if (gen !== playbackGeneration) {
      void sound.unloadAsync().catch(() => {});
      break;
    }
    activePlaybackSound = sound;
    await new Promise<void>((resolve) => {
      activePlaybackResolve = resolve;
      sound.setOnPlaybackStatusUpdate((status) => {
        if ("didJustFinish" in status && status.didJustFinish) {
          if (activePlaybackSound === sound) activePlaybackSound = null;
          if (activePlaybackResolve === resolve) activePlaybackResolve = null;
          void sound.unloadAsync().catch(() => {});
          resolve();
        }
      });
    });
    if (nextPending) pending = nextPending;
  }
  return { cloudFallback: usedCloud };
}

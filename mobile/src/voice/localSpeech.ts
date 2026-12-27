import { Audio } from "expo-av";
import type { TaskmasterClient } from "../transport/client";
import { getLocalVoiceNative, type LocalVoiceNativeStatus } from "../../modules/taskmaster-local-voice";
import { speakable, speechPieces } from "./voiceRouting";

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

type Spoken = Awaited<ReturnType<TaskmasterClient["synthesizeSpeech"]>>;
type Piece = { res: Spoken; sound: Audio.Sound | null };

/** Fetches one piece and loads it, so it can start the moment the piece before it ends. */
async function prepare(client: TaskmasterClient, text: string, opts?: { voice?: string; botId?: string }): Promise<Piece> {
  const res = await client.synthesizeSpeech(text, opts);
  if (!res.wavBase64) return { res, sound: null };
  const { sound } = await Audio.Sound.createAsync({ uri: `data:audio/wav;base64,${res.wavBase64}` }, { shouldPlay: false });
  return { res, sound };
}

/** Speaks on the phone piece by piece. The next piece is made and loaded while one plays. */
export async function speakOnMobile(
  client: TaskmasterClient,
  text: string,
  opts?: { voice?: string; botId?: string }
): Promise<{ cloudFallback: boolean }> {
  const pieces = speechPieces(speakable(text));
  if (pieces.length === 0) return { cloudFallback: false };
  await stopMobileSpeech();
  const gen = playbackGeneration;

  await Audio.setAudioModeAsync({
    allowsRecordingIOS: false,
    playsInSilentModeIOS: true,
  });

  const drop = (piece: Promise<Piece> | null) => void piece?.then((p) => p.sound?.unloadAsync()).catch(() => {});
  let usedCloud = false;
  let pending: Promise<Piece> | null = prepare(client, pieces[0]!, opts);
  for (let i = 0; pending; i++) {
    const { res, sound }: Piece = await pending;
    if (gen !== playbackGeneration) {
      void sound?.unloadAsync().catch(() => {});
      break;
    }
    const next: Promise<Piece> | null = i + 1 < pieces.length ? prepare(client, pieces[i + 1]!, opts) : null;
    // Its failure is dealt with when its turn comes, not as a stray error now.
    next?.catch(() => {});
    if (res.cloudFallback) usedCloud = true;
    if (sound) {
      activePlaybackSound = sound;
      try {
        await new Promise<void>((resolve, reject) => {
          activePlaybackResolve = resolve;
          sound.setOnPlaybackStatusUpdate((status) => {
            if ("didJustFinish" in status && status.didJustFinish) resolve();
            else if ("error" in status && status.error) reject(new Error(status.error));
          });
          sound.playAsync().catch(reject);
        });
      } catch (err) {
        drop(next);
        throw err;
      } finally {
        activePlaybackResolve = null;
        if (activePlaybackSound === sound) {
          activePlaybackSound = null;
          void sound.unloadAsync().catch(() => {});
        }
      }
    }
    if (gen !== playbackGeneration) {
      drop(next);
      break;
    }
    pending = next;
  }
  return { cloudFallback: usedCloud };
}

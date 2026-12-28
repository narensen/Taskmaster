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
  | { kind: "open"; bot: string; talk: boolean; session?: string; host?: string };

export interface TaskmasterLocalVoiceInterface {
  /** Opens the door to a computer and gives its port on this phone. */
  openRoad?(id: string, relay: string | null, near: string[]): Promise<number>;
  /** How that computer is reached now: straight, or through a relay. Nothing while it is not connected. */
  roadState?(id: string): Promise<{ straight: boolean; ms: number } | null>;
  /** This app: its build number, and whether Android lets it put a new version in place without asking. */
  appBuild?(): Promise<{ code: number; version: string; quiet: boolean; metered: boolean }>;
  /** The page last fetched, if there is one. */
  readPage?(): Promise<string | null>;
  dropPage?(): Promise<void>;
  /** Fetches a page and keeps it only if this app's own key signed it. */
  fetchPage?(base: string, token: string, sign: string): Promise<string>;
  /** Fetches a newer app and keeps it only if it is this app, newer, and signed with the same key. Gives its version. */
  fetchApp?(base: string, token: string, size: number): Promise<string>;
  /** Bytes of it that are here so far. */
  fetchedApp?(): Promise<number>;
  /** The version that waits to be installed. */
  waitingApp?(): Promise<string | null>;
  /** Puts it in place. Quietly means only if Android need not ask. False when it did not start. */
  installApp?(quietly: boolean): Promise<boolean>;
  takeLaunch?(): Promise<Launch | null>;
  setShortcuts?(bots: { id: string; name: string }[]): Promise<void>;
  /** Whom to listen to while the app is closed: `{said, calls, hosts}` as JSON. Null ends it. */
  followNotes?(wishes: string | null): Promise<void>;
  notesState?(): Promise<{ allowed: boolean; battery: boolean; fullScreen?: boolean; data?: boolean; maker?: string | null }>;
  /** Android's page for what still holds the app back: "data", "maker" or "limits". False when there is none. */
  askBackground?(what: string): Promise<boolean>;
  /** Opens Talk with this bot as a call. `host` is one entry of what `followNotes` takes, as JSON. */
  startTalk?(host: string, bot: string, name: string): Promise<void>;
  /** Android's own page: may a call fill the screen while the phone is locked. */
  askFullScreen?(): Promise<void>;
  keepFace?(bot: string, colour: string, picture: string): Promise<void>;
  /** Rings now, from this computer. Nothing is decided in it. */
  tryCall?(host: string, bot: string, name: string): Promise<void>;
  /** Talk through the computer: "onLiveVoice" then brings each sentence as "audio", a WAV in base64. */
  startDesk?(): Promise<void>;
  /** Plays a WAV. False when the person talked over it or stopped it. */
  playDesk?(wav: string, last: boolean): Promise<boolean>;
  /** Android's own question whether this app may run while the phone sleeps. */
  askBattery?(): Promise<void>;
  /** Android's page with this app's notifications. */
  notesSettings?(): Promise<void>;
  /** The colour of Android's own bar at the bottom. Without it that bar is black. */
  barColour?(hex: string, darkIcons: boolean): Promise<void>;
  addListener(event: "onLaunch", fn: () => void): { remove(): void };
  addListener(event: "onInstall", fn: (event: { problem: string }) => void): { remove(): void };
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
